//! Shared `--lines-dir` line-catalogue loader. Previously 4 byte-identical
//! (or near-identical) copies across `aggregator`, `api`,
//! `full-coverage-consumer`, and `schedule-reference` -- see
//! docs/superpowers/specs/2026-09-05-rust-service-deduplication-design.md
//! §3.4.

use std::path::PathBuf;

use chrono::{DateTime, NaiveDate, Utc};

use crate::LineDefinition;

/// Newtype around the parsed line catalogue.
///
/// `clap_derive` infers the type it downcasts an `ArgMatches` entry to from
/// the field's *syntactic* shape, not from the `value_parser`'s `Value`
/// type: a bare `Vec<LineDefinition>` field is always treated as "one
/// `LineDefinition` per CLI occurrence, collected via `ArgAction::Append`"
/// -- this panics at runtime ("Mismatch between definition and access of
/// `lines`") the moment `--lines-dir`/`LINES_DIR`/`default_value` actually
/// supplies a value. `parse_lines` instead produces the *entire* vec from a
/// single `--lines-dir` occurrence, so the field type must not look like
/// `Vec<T>` to the derive macro. This newtype (plus `Deref`) sidesteps
/// that -- every existing call site that treated a local `LineCatalogue`
/// as `&[LineDefinition]` continues to work unchanged.
#[derive(Debug, Clone, Default)]
pub struct LineCatalogue(pub Vec<LineDefinition>);

impl std::ops::Deref for LineCatalogue {
    type Target = Vec<LineDefinition>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Rejects a catalogue containing a `custom-`-prefixed line id, loudly, at
/// startup. That prefix is the ONLY thing distinguishing a private,
/// user-owned line from a public one at every privacy gate in `crates/api`
/// (`data::custom_lines::CUSTOM_LINE_ID_PREFIX` and its callers), and those
/// gates all assume the converse too: that anything without the prefix is
/// safe to serve anonymously. A catalogue file that claimed such an id
/// would quietly invert one of those checks. Nothing in `lines/*.toml` does
/// this today -- this makes it an enforced invariant rather than an
/// observed one, since the gates themselves cannot detect the violation.
/// Signal Box Audit, common-crate Low finding "A missing line catalogue
/// directory yields an empty catalogue, not an error": `glob()` (used by
/// `LineDefinition::from_dir`) does not error on a missing directory, and
/// TOML-parsing zero files trivially succeeds -- so a typo'd or missing
/// `--lines-dir`/`LINES_DIR` used to load a silently EMPTY catalogue rather
/// than failing startup. Every real caller of this catalogue (the matcher,
/// LDBWS sampling, full-coverage gating) treats "zero lines" as a valid,
/// unremarkable state rather than a configuration error, so nothing further
/// downstream would ever notice -- the service would just run
/// indefinitely, reporting no incidents ever match anything.
/// The incident-lines backfill (now `writer-maintenance
/// backfill-incident-lines`) already had to guard
/// this itself (`anyhow::ensure!(!lines.is_empty(), ...)`) precisely
/// because this function didn't; every OTHER real caller
/// (`aggregator`/`api`'s main service/`full-coverage-consumer`/
/// `schedule-reference`/`trust-backlog-consumer`, all via `value_parser =
/// parse_lines` on their `--lines-dir` clap arg) had no such guard at all.
/// Checking both cases here, once, closes it for every caller instead of
/// relying on each to remember its own post-hoc check.
///
/// Returns the lines open on London's date today ([`open_on`]): a line with
/// an `opens` date still to come is left out. [`parse_lines_unfiltered`]
/// loads every line.
pub fn parse_lines(path: &str) -> anyhow::Result<LineCatalogue> {
    parse_lines_on(path, catalogue_date(Utc::now()))
}

/// [`parse_lines`] on London date `today` (tests, and tooling that asks
/// about another day).
pub fn parse_lines_on(path: &str, today: NaiveDate) -> anyhow::Result<LineCatalogue> {
    let catalogue = open_on(parse_lines_unfiltered(path)?, today);
    anyhow::ensure!(
        !catalogue.is_empty(),
        "every line in line-catalogue directory {path:?} opens after {today} -- refusing to start \
         with an empty line catalogue"
    );
    Ok(catalogue)
}

/// Every line in `path`, opened or not: [`parse_lines`] without the `opens`
/// gate, for `line-catalogue-validator` and tooling that must see the lines
/// still to open. Never the catalogue a service serves.
pub fn parse_lines_unfiltered(path: &str) -> anyhow::Result<LineCatalogue> {
    let dir = PathBuf::from(path);
    anyhow::ensure!(
        dir.is_dir(),
        "line-catalogue directory {path:?} does not exist (or is not a directory) -- refusing \
         to start with a silently empty line catalogue. Check --lines-dir/LINES_DIR for a typo."
    );
    let catalogue = LineDefinition::from_dir(&dir).map(LineCatalogue)?;
    anyhow::ensure!(
        !catalogue.is_empty(),
        "line-catalogue directory {path:?} exists but contains no `*.toml` line definitions -- \
         refusing to start with a silently empty line catalogue. Check --lines-dir/LINES_DIR for \
         a typo."
    );
    reject_reserved_ids(&catalogue, path)?;
    Ok(catalogue)
}

/// Fails when a catalogue line claims a `custom-` id (see [`parse_lines`]);
/// `origin` names where the catalogue came from.
pub fn reject_reserved_ids(catalogue: &[LineDefinition], origin: &str) -> anyhow::Result<()> {
    if let Some(offender) = catalogue.iter().find(|l| l.id.starts_with("custom-")) {
        anyhow::bail!(
            "catalogue line id {:?} uses the `custom-` prefix, which is reserved for private \
             user-created lines -- rename it in {origin}",
            offender.id
        );
    }
    Ok(())
}

/// The London date the `opens` gate compares against at instant `at`: the
/// calendar date, as the api's `london_today()` reads it, so a line opening
/// on 14 December is open from 00:00 London time that day (GMT or BST),
/// before its first train. Not the 02:00 rail day
/// (`crate::rail_day::current_rail_day`): an `opens` date is a public
/// opening day, not a timetable service date.
pub fn catalogue_date(at: DateTime<Utc>) -> NaiveDate {
    crate::zone::london_date(at)
}

/// The lines of `catalogue` open on London date `today`
/// ([`LineDefinition::is_open`]), in their order. Each line left out is
/// logged (info) with its date, so a service's startup log says which
/// lines it hides and until when.
///
/// The gate is applied when a catalogue is loaded, and every service loads
/// its catalogue once, at startup (lines/SCHEMA.md, "Lines that have not
/// opened"): a line appears in a running service at its first start on or
/// after its `opens` date, never mid-run.
pub fn open_on(catalogue: LineCatalogue, today: NaiveDate) -> LineCatalogue {
    let (open, hidden): (Vec<_>, Vec<_>) = catalogue
        .0
        .into_iter()
        .partition(|line| line.is_open(today));
    for line in &hidden {
        tracing::info!(
            line_id = %line.id,
            opens = ?line.opens,
            %today,
            "catalogue line has not opened yet -- left out; it appears at the first start on or \
             after its opens date"
        );
    }
    LineCatalogue(open)
}

/// The earliest `opens` date after London date `today` in `lines` (an
/// unfiltered catalogue: [`parse_lines_unfiltered`],
/// `ds_lines::embedded_unfiltered`), if any line still has one to come:
/// the day a service started today next needs a restart to show a line.
pub fn next_opening(lines: &[LineDefinition], today: NaiveDate) -> Option<NaiveDate> {
    lines
        .iter()
        .filter_map(|line| line.opens)
        .filter(|opens| *opens > today)
        .min()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_lines_rejects_a_nonexistent_directory() {
        // Was: "treats a nonexistent directory as an empty catalogue" --
        // `glob()` (inside `LineDefinition::from_dir`) does not error on a
        // missing directory, so this used to succeed with zero lines. See
        // this function's own doc comment (Signal Box Audit finding "A
        // missing line catalogue directory yields an empty catalogue, not
        // an error"): a typo'd `--lines-dir`/`LINES_DIR` must fail loudly
        // at startup instead.
        let err = parse_lines("/nonexistent/path/that/should/not/exist")
            .expect_err("a nonexistent catalogue directory must not load")
            .to_string();
        assert!(
            err.contains("does not exist"),
            "the error must explain why: {err}"
        );
    }

    #[test]
    fn parse_lines_rejects_an_existing_but_empty_directory() {
        let dir =
            std::env::temp_dir().join(format!("parse-lines-empty-dir-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create fixture dir");

        let result = parse_lines(dir.to_str().expect("utf8 temp path"));

        std::fs::remove_dir(&dir).ok();

        let err = result
            .expect_err("a catalogue directory with no *.toml files must not load")
            .to_string();
        assert!(
            err.contains("no `*.toml` line definitions"),
            "the error must explain why: {err}"
        );
    }

    #[test]
    fn parse_lines_rejects_a_catalogue_file_claiming_a_custom_prefixed_id() {
        let dir =
            std::env::temp_dir().join(format!("parse-lines-custom-prefix-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create fixture dir");
        let file = dir.join("impostor.toml");
        std::fs::write(
            &file,
            "id = \"custom-impostor\"\nname = \"Impostor\"\nmode = \"national-rail\"\n\
             category = \"main-line\"\noperators = [\"SW\"]\n\n\
             [[stations]]\ncrs = \"WOK\"\nrole = \"principal\"\n",
        )
        .expect("write fixture line file");

        let result = parse_lines(dir.to_str().expect("utf8 temp path"));

        std::fs::remove_file(&file).ok();
        std::fs::remove_dir(&dir).ok();

        let err = result
            .expect_err("a `custom-` catalogue id must not load")
            .to_string();
        assert!(
            err.contains("custom-impostor") && err.contains("reserved"),
            "the error must name the offending id and why it's rejected: {err}"
        );
    }

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).expect("a real date")
    }

    fn utc(text: &str) -> DateTime<Utc> {
        text.parse().expect("an RFC 3339 instant")
    }

    /// A minimal line file, with `opens = "<opens>"` when given.
    fn line_toml(id: &str, opens: Option<&str>) -> String {
        let opens = opens
            .map(|d| format!("opens = \"{d}\"\n"))
            .unwrap_or_default();
        format!(
            "id = \"{id}\"\nname = \"{id}\"\nmode = \"national-rail\"\n\
             category = \"main-line\"\noperators = [\"SW\"]\n{opens}\n\
             [[stations]]\ncrs = \"WOK\"\nrole = \"principal\"\n"
        )
    }

    fn line(id: &str, opens: Option<&str>) -> LineDefinition {
        LineDefinition::from_toml(&line_toml(id, opens), std::path::Path::new("fixture.toml"))
            .expect("fixture line parses")
    }

    fn ids(catalogue: &LineCatalogue) -> Vec<&str> {
        catalogue.iter().map(|l| l.id.as_str()).collect()
    }

    /// A temporary catalogue directory of `lines`, removed on drop.
    struct FixtureDir(PathBuf);

    impl FixtureDir {
        fn new(name: &str, lines: &[(&str, Option<&str>)]) -> Self {
            let dir = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).expect("create fixture dir");
            for (id, opens) in lines {
                std::fs::write(dir.join(format!("{id}.toml")), line_toml(id, *opens))
                    .expect("write fixture line file");
            }
            Self(dir)
        }

        fn path(&self) -> &str {
            self.0.to_str().expect("utf8 temp path")
        }
    }

    impl Drop for FixtureDir {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).ok();
        }
    }

    #[test]
    fn a_line_opens_on_its_date_not_the_day_before() {
        let gated = line("gated", Some("2028-12-14"));
        assert_eq!(gated.opens, Some(date(2028, 12, 14)));
        assert!(!gated.is_open(date(2028, 12, 13)), "the day before: closed");
        assert!(gated.is_open(date(2028, 12, 14)), "its date: open");
        assert!(gated.is_open(date(2029, 1, 1)), "after: open");
    }

    #[test]
    fn a_line_without_opens_is_always_open_and_serialises_as_before() {
        let plain = line("plain", None);
        assert_eq!(plain.opens, None);
        assert!(plain.is_open(NaiveDate::MIN));
        assert!(plain.is_open(NaiveDate::MAX));
        let json = serde_json::to_value(&plain).expect("serialises");
        assert!(json.get("opens").is_none(), "no opens key: {json}");
        let gated = serde_json::to_value(line("gated", Some("2028-12-14"))).expect("serialises");
        assert_eq!(gated["opens"], "2028-12-14");
    }

    #[test]
    fn a_malformed_opens_date_does_not_load() {
        for bad in ["2028-13-01", "14/12/2028", "2028-12-14T00:00:00Z", ""] {
            let text = line_toml("bad", Some(bad));
            assert!(
                LineDefinition::from_toml(&text, std::path::Path::new("bad.toml")).is_err(),
                "{bad:?} must not parse"
            );
        }
        // Unquoted TOML dates are not the format either.
        for bad in ["2028-12-14", "2028-12-14T00:00:00"] {
            let text = line_toml("bad", None).replace(
                "\n\n[[stations]]",
                &format!("\nopens = {bad}\n\n[[stations]]"),
            );
            assert!(text.contains("opens = 2028"), "{text}");
            assert!(
                LineDefinition::from_toml(&text, std::path::Path::new("bad.toml")).is_err(),
                "{bad:?} must not parse"
            );
        }
    }

    #[test]
    fn open_on_keeps_open_lines_in_order_and_drops_the_rest() {
        let catalogue = LineCatalogue(vec![
            line("a", None),
            line("b", Some("2028-12-15")),
            line("c", Some("2028-12-14")),
            line("d", Some("2020-01-01")),
        ]);
        assert_eq!(
            ids(&open_on(catalogue.clone(), date(2028, 12, 14))),
            ["a", "c", "d"]
        );
        assert_eq!(
            ids(&open_on(catalogue.clone(), date(2028, 12, 15))),
            ["a", "b", "c", "d"]
        );
        assert_eq!(ids(&open_on(catalogue, date(2019, 1, 1))), ["a"]);
    }

    #[test]
    fn the_gate_reads_londons_calendar_date() {
        // BST: 23:30 UTC on the 13th is 00:30 London on the 14th.
        assert_eq!(
            catalogue_date(utc("2027-06-13T23:30:00Z")),
            date(2027, 6, 14)
        );
        assert_eq!(
            catalogue_date(utc("2027-06-13T22:59:59Z")),
            date(2027, 6, 13)
        );
        // GMT: London is UTC.
        assert_eq!(
            catalogue_date(utc("2028-12-13T23:59:59Z")),
            date(2028, 12, 13)
        );
        assert_eq!(
            catalogue_date(utc("2028-12-14T00:00:00Z")),
            date(2028, 12, 14)
        );
        // Not the 02:00 rail day: 01:00 London on the opening day is open.
        let gated = line("gated", Some("2027-06-14"));
        assert!(gated.is_open(catalogue_date(utc("2027-06-14T00:00:00Z"))));
        assert!(!gated.is_open(catalogue_date(utc("2027-06-13T22:30:00Z"))));
        // The autumn change (31 Oct 2027, 02:00 BST to 01:00 GMT): both
        // readings of 01:30 are the 31st.
        assert_eq!(
            catalogue_date(utc("2027-10-31T00:30:00Z")),
            date(2027, 10, 31)
        );
        assert_eq!(
            catalogue_date(utc("2027-10-31T01:30:00Z")),
            date(2027, 10, 31)
        );
    }

    #[test]
    fn next_opening_is_the_earliest_date_still_to_come() {
        let lines = [
            line("a", None),
            line("b", Some("2029-03-01")),
            line("c", Some("2028-12-14")),
        ];
        assert_eq!(
            next_opening(&lines, date(2028, 1, 1)),
            Some(date(2028, 12, 14))
        );
        assert_eq!(
            next_opening(&lines, date(2028, 12, 14)),
            Some(date(2029, 3, 1))
        );
        assert_eq!(next_opening(&lines, date(2029, 3, 1)), None);
        assert_eq!(next_opening(&lines[..1], date(2028, 1, 1)), None);
    }

    #[test]
    fn parse_lines_on_gates_a_directory_and_unfiltered_does_not() {
        let dir = FixtureDir::new(
            "parse-lines-opens",
            &[("live", None), ("soon", Some("2028-12-14"))],
        );
        let before = parse_lines_on(dir.path(), date(2028, 12, 13)).expect("loads");
        assert_eq!(ids(&before), ["live"]);
        let on = parse_lines_on(dir.path(), date(2028, 12, 14)).expect("loads");
        assert_eq!(ids(&on), ["live", "soon"]);
        let all = parse_lines_unfiltered(dir.path()).expect("loads");
        assert_eq!(ids(&all), ["live", "soon"]);
        // Today's gate: the fixture date is far enough out to be unopened.
        let far = FixtureDir::new(
            "parse-lines-opens-far",
            &[("live", None), ("later", Some("9999-12-31"))],
        );
        assert_eq!(ids(&parse_lines(far.path()).expect("loads")), ["live"]);
    }

    #[test]
    fn parse_lines_refuses_a_catalogue_with_no_line_open_yet() {
        let dir = FixtureDir::new("parse-lines-none-open", &[("soon", Some("2028-12-14"))]);
        let err = parse_lines_on(dir.path(), date(2028, 12, 13))
            .expect_err("nothing open must not load")
            .to_string();
        assert!(err.contains("opens after"), "{err}");
        assert!(parse_lines_unfiltered(dir.path()).is_ok());
    }

    #[test]
    fn line_catalogue_derefs_to_the_inner_vec() {
        let catalogue = LineCatalogue(vec![]);
        assert_eq!(catalogue.len(), 0);
    }
}
