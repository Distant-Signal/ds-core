//! Checks `crates/ds-store/reference-data/station-crs-groups.csv` (DS-638),
//! the source of the `station_crs_groups` table's seed: its shape (header,
//! three-letter upper-case CRS codes, role `public` exactly on the row
//! where the member is the group's own CRS, one public row per group, a CRS
//! in at most one group) and that every CRS is a real one in the vendored
//! `reference-data/crs-tiploc.csv`. Works offline; the fast tier runs it.
//! `ds_store::station_groups::StationGroups::from_rows` enforces the same
//! shape at load time, and a ds-store test checks the migration seed equals
//! this file.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::checks::{Finding, Severity};
use crate::reference::ReferenceData;

const HEADER: &str = "group_crs,member_crs,role";

fn is_crs(value: &str) -> bool {
    value.len() == 3 && value.bytes().all(|b| b.is_ascii_uppercase())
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
    if lines.next().map(|(_, l)| l) != Some(HEADER) {
        error(1, format!("the header must be {HEADER}"));
        return findings;
    }
    let mut group_of: HashMap<String, (String, usize)> = HashMap::new();
    let mut groups: Vec<(String, usize)> = Vec::new();
    let mut public: HashSet<String> = HashSet::new();
    for (n, line) in lines.filter(|(_, l)| !l.is_empty()) {
        let cols: Vec<&str> = line.split(',').map(str::trim).collect();
        let [group, member, role] = cols.as_slice() else {
            error(n, format!("expected 3 columns in {line:?}"));
            continue;
        };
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
        let csv = "group_crs,member_crs,role\nSTP,STP,public\nSTP,SPL,member\nSTP,SPX,member\n";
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
