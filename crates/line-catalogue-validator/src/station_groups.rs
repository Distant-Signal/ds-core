//! Checks `crates/ds-store/reference-data/station-crs-groups.csv` (DS-638),
//! the source of the `station_crs_groups` table's seed: its shape (header,
//! three-letter upper-case CRS codes, role `public` exactly on the row
//! where the member is the group's own CRS, one public row per group, a CRS
//! in at most one group; an optional `label` column that is non-blank
//! sentence-case text, free of em dashes and ellipses, only on a member row
//! and unique within its group) and that every CRS is a real one in the vendored
//! `reference-data/crs-tiploc.csv`. Works offline; the fast tier runs it.
//! `ds_store::station_groups::StationGroups::from_rows` enforces the same
//! shape at load time, and a ds-store test checks the migration seed equals
//! this file.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::checks::{Finding, Severity};
use crate::reference::ReferenceData;

const HEADER: &str = "group_crs,member_crs,role,label";
/// The header before the `label` column; still accepted, with 3 columns.
const HEADER_UNLABELLED: &str = "group_crs,member_crs,role";

fn is_crs(value: &str) -> bool {
    value.len() == 3 && value.bytes().all(|b| b.is_ascii_uppercase())
}

/// Why `label` is not a sentence-case board label, or `None`: it starts
/// upper-case and has no em dash, en dash, ellipsis, arrow or double space.
fn label_problem(label: &str) -> Option<&'static str> {
    if !label.chars().next().is_some_and(char::is_uppercase) {
        return Some("must start with a capital letter");
    }
    if label.contains(['\u{2014}', '\u{2013}', '\u{2026}', '\u{2192}']) || label.contains("...") {
        return Some("must not have a dash, ellipsis or arrow");
    }
    if label.contains("  ") || label.chars().any(char::is_control) {
        return Some("has stray whitespace");
    }
    // Sentence case: no word after the first starts with a capital and goes
    // on in lower case (an all-capitals or digit code such as "4A" is fine).
    let title_cased = label.split(' ').skip(1).any(|w| {
        w.chars().next().is_some_and(char::is_uppercase)
            && w.chars().skip(1).any(char::is_lowercase)
    });
    title_cased.then_some("must be sentence case")
}

/// Findings for `csv` (the file's text), read from `path`.
pub(crate) fn validate_text(path: &Path, csv: &str, reference: &ReferenceData) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut error = |line_no: usize, message: String| {
        findings.push(Finding {
            path: path.to_path_buf(),
            line_no: Some(line_no),
            severity: Severity::Error,
            message,
        });
    };
    let mut lines = csv.lines().enumerate().map(|(i, l)| (i + 1, l.trim()));
    let columns = match lines.next().map(|(_, l)| l) {
        Some(HEADER) => 4,
        Some(HEADER_UNLABELLED) => 3,
        _ => {
            error(1, format!("the header must be {HEADER}"));
            return findings;
        }
    };
    let mut group_labels: HashSet<(String, String)> = HashSet::new();
    let mut group_of: HashMap<String, (String, usize)> = HashMap::new();
    let mut groups: Vec<(String, usize)> = Vec::new();
    let mut public: HashSet<String> = HashSet::new();
    for (n, line) in lines.filter(|(_, l)| !l.is_empty()) {
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        if cols.len() != columns {
            error(n, format!("expected {columns} columns in {line:?}"));
            continue;
        }
        let (group, member, role) = (&cols[0], &cols[1], &cols[2]);
        let label = cols.get(3).copied().unwrap_or("");
        for crs in [group, member] {
            if !is_crs(crs) {
                error(n, format!("{crs:?} is not a three-letter upper-case CRS"));
            } else if !reference.known_crs(crs) {
                error(
                    n,
                    format!("{crs} is not a CRS in reference-data/crs-tiploc.csv"),
                );
            }
        }
        match *role {
            "public" | "member" => {
                if (*role == "public") != (group == member) {
                    error(
                        n,
                        format!(
                            "{group}/{member}: role {role}, but only the row whose member is \
                             the group's own CRS is public"
                        ),
                    );
                }
            }
            other => error(n, format!("unknown role {other:?} (public or member)")),
        }
        if !label.is_empty() {
            if *role == "public" {
                error(n, format!("{group}/{member}: the public row has no label"));
            }
            if let Some(problem) = label_problem(label) {
                error(
                    n,
                    format!("{group}/{member}: the label {label:?} {problem}"),
                );
            }
            if !group_labels.insert(((*group).to_owned(), label.to_owned())) {
                error(
                    n,
                    format!("{group}: the label {label:?} is used by two members"),
                );
            }
        }
        if let Some((previous, at)) = group_of.get(*member) {
            error(
                n,
                format!(
                    "{member} is already in group {previous} (line {at}): a CRS is in one group"
                ),
            );
        } else {
            group_of.insert((*member).to_owned(), ((*group).to_owned(), n));
        }
        if *role == "public" && !public.insert((*group).to_owned()) {
            error(n, format!("group {group} has two public rows"));
        }
        if !groups.iter().any(|(g, _)| g == *group) {
            groups.push(((*group).to_owned(), n));
        }
    }
    for (group, n) in groups {
        if !public.contains(&group) {
            error(
                n,
                format!("group {group} has no public row ({group},{group},public)"),
            );
        }
    }
    findings
}

/// Read and check the file at `path`.
pub(crate) fn validate(path: &Path, reference: &ReferenceData) -> anyhow::Result<Vec<Finding>> {
    let csv = std::fs::read_to_string(path)
        .map_err(|e| anyhow::anyhow!("reading {}: {e}", path.display()))?;
    Ok(validate_text(path, &csv, reference))
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn reference(crs: &[&str]) -> ReferenceData {
        let mut r = ReferenceData::default();
        for c in crs {
            r.crs_to_tiploc.insert((*c).to_owned(), HashSet::new());
        }
        r
    }

    fn run(csv: &str) -> Vec<String> {
        let r = reference(&["STP", "SPL", "SPX", "SFA", "SDI"]);
        validate_text(Path::new("g.csv"), csv, &r)
            .into_iter()
            .map(|f| f.message)
            .collect()
    }

    fn flagged(csv: &str) -> bool {
        !run(csv).is_empty()
    }

    #[test]
    fn a_good_file_has_no_findings() {
        let csv = "group_crs,member_crs,role,label\nSTP,STP,public,\nSTP,SPL,member,Thameslink platforms\nSTP,SPX,member,\n";
        assert!(!flagged(csv));
    }

    #[test]
    fn the_shipped_file_is_valid_against_the_vendored_crs_list() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let reference = ReferenceData::from_vendored_csvs(
            &root.join("reference-data/crs-tiploc.csv"),
            &root.join("reference-data/toc-codes.csv"),
        )
        .unwrap();
        let path = root.join("crates/ds-store/reference-data/station-crs-groups.csv");
        let findings = validate(&path, &reference).unwrap();
        assert!(
            findings.is_empty(),
            "{:?}",
            findings.iter().map(|f| &f.message).collect::<Vec<_>>()
        );
    }

    #[test]
    fn labels_are_checked() {
        let h = "group_crs,member_crs,role,label\n";
        let base = "STP,STP,public,\n";
        assert!(!flagged(&format!(
            "{h}{base}STP,SPL,member,Thameslink platforms\nSTP,SPX,member,\n"
        )));
        // An old three-column file is still fine.
        assert!(!flagged(
            "group_crs,member_crs,role\nSTP,STP,public\nSTP,SPL,member\n"
        ));
        // Wrong column count for the header.
        assert!(flagged(&format!("{h}STP,STP,public\n")));
        assert!(flagged("group_crs,member_crs,role\nSTP,STP,public,x\n"));
        // On the public row; not capitalised; title case; dashes and ellipses;
        // stray spacing; a label used twice in a group.
        assert!(flagged(&format!("{h}STP,STP,public,Main\n")));
        assert!(flagged(&format!(
            "{h}{base}STP,SPL,member,thameslink platforms\n"
        )));
        assert!(flagged(&format!(
            "{h}{base}STP,SPL,member,Thameslink Platforms\n"
        )));
        assert!(flagged(&format!(
            "{h}{base}STP,SPL,member,Low \u{2014} level\n"
        )));
        assert!(flagged(&format!("{h}{base}STP,SPL,member,Low level...\n")));
        assert!(flagged(&format!("{h}{base}STP,SPL,member,Low  level\n")));
        assert!(flagged(&format!(
            "{h}{base}STP,SPL,member,Low level\nSTP,SPX,member,Low level\n"
        )));
        // The same label in two groups, and a code such as 4A, are fine.
        assert!(!flagged(&format!(
            "{h}{base}STP,SPL,member,Platforms 4A and 4B\nSFA,SFA,public,\nSFA,SDI,member,Platforms 4A and 4B\n"
        )));
    }

    #[test]
    fn shape_and_membership_problems_are_reported() {
        let h = "group_crs,member_crs,role\n";
        assert_eq!(run("bad\n").len(), 1);
        assert!(flagged(&format!("{h}STP,SPL,member\n")), "no public row");
        assert!(flagged(&format!("{h}STP,STP,member\n")));
        assert!(flagged(&format!("{h}STP,SPL,public\n")));
        assert!(flagged(&format!("{h}stp,stp,public\n")));
        assert!(flagged(&format!("{h}STP,STP,other\n")));
        assert!(flagged(&format!("{h}STP,STP,public\nSTP,STP,public\n")));
        // A member in two groups; a public CRS as another group's member.
        assert!(flagged(&format!(
            "{h}STP,STP,public\nSTP,SPL,member\nSFA,SFA,public\nSFA,SPL,member\n"
        )));
        assert!(flagged(&format!(
            "{h}STP,STP,public\nSFA,SFA,public\nSFA,STP,member\n"
        )));
        // A CRS the reference list does not know.
        assert!(flagged(&format!("{h}ZZZ,ZZZ,public\n")));
    }
}
