//! The line catalogue (`lines/*.toml`), embedded in every binary that links
//! this crate (repo split spec §5.1 and §9, phase 3, item 5). Images no
//! longer copy `lines/` in: a service loads the catalogue it was built with.
//!
//! `--lines-dir`/`LINES_DIR` still overrides it, for local development
//! against an edited catalogue: every service's flag defaults to
//! [`EMBEDDED`] and parses through [`parse_lines`].
//!
//! `line-catalogue-validator` still reads `lines/` from disk: it checks the
//! files themselves.
//!
//! ## The `opens` gate
//!
//! A line may be defined before its route opens, with an `opens` date
//! (lines/SCHEMA.md, "Lines that have not opened"). [`embedded`] and
//! [`parse_lines`] return only the lines open on London's date when they
//! are called (`common::config::open_on`), so every service, which loads
//! its catalogue once at startup, never matches, samples, reports or lists
//! a line before it opens, and shows it from its first start on or after
//! the date. The `*_unfiltered` loaders return every line, for tooling
//! that must see the lines still to open; the `*_on` loaders take the date.

use common::LineDefinition;
pub use common::config::LineCatalogue;
pub use common::config::{catalogue_date, next_opening, open_on};
use common::local_time::london_date;
use common::time::{Day, Instant};

include!(concat!(env!("OUT_DIR"), "/catalogue.rs"));

/// The `--lines-dir` value (and every service's default) that selects the
/// embedded catalogue. A directory named `embedded` is `./embedded`.
pub const EMBEDDED: &str = "embedded";

/// The catalogue this binary was built with, checked as
/// `common::config::parse_lines` checks a directory: the lines open on
/// London's date today ([`embedded_on`]).
pub fn embedded() -> anyhow::Result<LineCatalogue> {
    embedded_on(london_date(Instant::now()))
}

/// [`embedded`] on London date `today`.
pub fn embedded_on(today: Day) -> anyhow::Result<LineCatalogue> {
    let catalogue = open_on(embedded_unfiltered()?, today.into());
    anyhow::ensure!(
        !catalogue.is_empty(),
        "every line in the embedded line catalogue opens after {today}"
    );
    Ok(catalogue)
}

/// Every line this binary was built with, opened or not (no `opens` gate):
/// for tooling, never the catalogue a service serves.
pub fn embedded_unfiltered() -> anyhow::Result<LineCatalogue> {
    let lines = LineDefinition::from_files(FILES.iter().copied(), PASS_THROUGH)?;
    anyhow::ensure!(!lines.is_empty(), "the embedded line catalogue is empty");
    common::config::reject_reserved_ids(&lines, "the embedded line catalogue")?;
    Ok(LineCatalogue(lines))
}

/// The `--lines-dir` value parser: [`EMBEDDED`] is the embedded catalogue,
/// anything else a directory (`common::config::parse_lines`). Either way,
/// the lines open on London's date today ([`parse_lines_on`]).
pub fn parse_lines(lines_dir: &str) -> anyhow::Result<LineCatalogue> {
    parse_lines_on(lines_dir, london_date(Instant::now()))
}

/// [`parse_lines`] on London date `today`.
pub fn parse_lines_on(lines_dir: &str, today: Day) -> anyhow::Result<LineCatalogue> {
    if lines_dir == EMBEDDED {
        embedded_on(today)
    } else {
        common::config::parse_lines_on(lines_dir, today.into())
    }
}

/// [`parse_lines`] without the `opens` gate: every line, opened or not.
pub fn parse_lines_unfiltered(lines_dir: &str) -> anyhow::Result<LineCatalogue> {
    if lines_dir == EMBEDDED {
        embedded_unfiltered()
    } else {
        common::config::parse_lines_unfiltered(lines_dir)
    }
}

/// The core reference data in `reference-data/`, which
/// `line-catalogue-validator` checks the catalogue against, embedded for
/// other crates' tests: the directory stays in `ds-core` when they leave it
/// (repo split spec §9, phase 4). Only a crate that names a constant
/// carries its bytes.
pub mod reference_data {
    /// `reference-data/toc-codes.csv`: ATOC code, operator name.
    pub const TOC_CODES_CSV: &str = include_str!("../../../reference-data/toc-codes.csv");
    /// `reference-data/extra-toc-codes.csv`: operator codes the timetable
    /// uses that [`TOC_CODES_CSV`] lacks, same columns.
    pub const EXTRA_TOC_CODES_CSV: &str =
        include_str!("../../../reference-data/extra-toc-codes.csv");
    /// `reference-data/crs-tiploc.csv`: CRS, TIPLOC, name.
    pub const CRS_TIPLOC_CSV: &str = include_str!("../../../reference-data/crs-tiploc.csv");
}

/// The names of the embedded `lines/*.toml` files, sorted.
pub fn file_names() -> impl Iterator<Item = &'static str> {
    FILES.iter().map(|(name, _)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../lines");

    /// Every field of every line, in order, comparably: the serialised
    /// line (maps sorted: `severity_overrides` is a `HashMap`, so its
    /// `Debug` order varies) and its pass-through legs, which are never
    /// serialised.
    fn canonical(catalogue: &LineCatalogue) -> Vec<(serde_json::Value, String)> {
        catalogue
            .iter()
            .map(|line| {
                let value = serde_json::to_value(line).expect("serialises");
                (value, format!("{:?}", line.pass_through))
            })
            .collect()
    }

    /// The proof that embedding changes nothing: the embedded catalogue is
    /// the one `--lines-dir lines/` loads, every field of every line
    /// (pass-through stations included), in the same order.
    #[test]
    fn the_embedded_catalogue_is_the_lines_directory() {
        let from_dir = common::config::parse_lines_unfiltered(LINES_DIR).expect("lines/ loads");
        let embedded = embedded_unfiltered().expect("the embedded catalogue loads");
        assert_eq!(embedded.len(), from_dir.len());
        assert_eq!(canonical(&embedded), canonical(&from_dir));
        assert!(
            embedded.iter().any(|line| !line.pass_through.is_empty()),
            "the generated pass-through file is embedded"
        );
    }

    #[test]
    fn every_toml_file_is_embedded() {
        let mut on_disk: Vec<String> = std::fs::read_dir(LINES_DIR)
            .expect("lines/ exists")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
            .map(|path| {
                path.file_name()
                    .expect("name")
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        on_disk.sort();
        assert_eq!(file_names().collect::<Vec<_>>(), on_disk);
    }

    #[test]
    fn parse_lines_picks_the_embedded_catalogue_or_a_directory() {
        let embedded = parse_lines(EMBEDDED).expect("embedded");
        let from_dir = parse_lines(LINES_DIR).expect("directory");
        assert_eq!(canonical(&embedded), canonical(&from_dir));
        assert!(parse_lines("/nonexistent/lines").is_err());
        let embedded = parse_lines_unfiltered(EMBEDDED).expect("embedded");
        let from_dir = parse_lines_unfiltered(LINES_DIR).expect("directory");
        assert_eq!(canonical(&embedded), canonical(&from_dir));
        assert!(parse_lines_unfiltered("/nonexistent/lines").is_err());
    }

    /// The lines of `lines/` that set `opens` (lines/SCHEMA.md, "Lines that
    /// have not opened"). None does yet. A pull request that adds one names
    /// it here, so adding a pre-opening line is a deliberate, reviewed step,
    /// and deletes it again with the field once the line has opened.
    const GATED: &[&str] = &[];

    #[test]
    fn only_the_listed_lines_set_opens() {
        let all = embedded_unfiltered().expect("the embedded catalogue loads");
        let gated: Vec<&str> = all
            .iter()
            .filter(|line| line.opens.is_some())
            .map(|line| line.id.as_str())
            .collect();
        assert_eq!(
            gated, GATED,
            "lines/*.toml files with `opens` must be listed in GATED (lines/SCHEMA.md)"
        );
    }

    /// A line without `opens` is in every loader's catalogue on every date,
    /// unchanged; a line with one is in it only from its date.
    #[test]
    fn the_gate_leaves_lines_without_opens_alone() {
        let all = embedded_unfiltered().expect("loads");
        let ungated = LineCatalogue(
            all.iter()
                .filter(|line| line.opens.is_none())
                .cloned()
                .collect(),
        );
        assert_eq!(
            canonical(&embedded_on(Day::MIN).expect("loads")),
            canonical(&ungated)
        );
        assert_eq!(
            canonical(&embedded_on(Day::MAX).expect("loads")),
            canonical(&all)
        );
        for catalogue in [
            embedded().expect("loads"),
            parse_lines(EMBEDDED).expect("loads"),
        ] {
            let today = canonical(&catalogue);
            for line in canonical(&ungated) {
                assert!(today.contains(&line), "{line:?} is in today's catalogue");
            }
        }
    }

    /// `parse_lines_on` gates a `--lines-dir` directory as it does the
    /// embedded catalogue, and the unfiltered loader keeps every line.
    #[test]
    fn a_directory_is_gated_on_the_given_date() {
        let dir = std::env::temp_dir().join(format!("ds-lines-opens-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create fixture dir");
        for (id, opens) in [("live", ""), ("soon", "opens = \"2028-12-14\"\n")] {
            std::fs::write(
                dir.join(format!("{id}.toml")),
                format!(
                    "id = \"{id}\"\nname = \"{id}\"\nmode = \"national-rail\"\n\
                     category = \"main-line\"\noperators = [\"SW\"]\n{opens}\n\
                     [[stations]]\ncrs = \"WOK\"\nrole = \"principal\"\n"
                ),
            )
            .expect("write fixture line file");
        }
        let path = dir.to_str().expect("utf8 temp path").to_owned();
        let ids = |catalogue: LineCatalogue| -> Vec<String> {
            catalogue.iter().map(|line| line.id.clone()).collect()
        };
        let day = |d: u32| Day::from_ymd_opt(2028, 12, d).expect("a real date");
        let before = parse_lines_on(&path, day(13)).map(ids);
        let on = parse_lines_on(&path, day(14)).map(ids);
        let all = parse_lines_unfiltered(&path).map(ids);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(before.expect("loads"), ["live"]);
        assert_eq!(on.expect("loads"), ["live", "soon"]);
        assert_eq!(all.expect("loads"), ["live", "soon"]);
    }
}
