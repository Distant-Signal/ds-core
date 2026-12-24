//! Station CRS groups (DS-638): one public CRS standing for several
//! physical stations that each have their own CRS and TIPLOCs, such as
//! St Pancras International (`STP`) over `SPL` (Thameslink, TIPLOC
//! `STPXBOX`) and `SPX` (the international platforms, TIPLOC `STPANCI`).
//!
//! The `station_crs_groups` table (migrations 20261129100000,
//! 20261129120000, 20261129140000 and, for the `label` column,
//! 20261129150000) holds a row for every member of a group including the
//! group's own CRS, whose row has role `public`. The source of truth is
//! `reference-data/station-crs-groups.csv`, which the seed migrations
//! together equal (a test in this module checks it).
//!
//! # Semantics
//!
//! - **Expansion is one way.** [`StationGroups::expand`] of a group's public
//!   CRS (`STP`) returns every member, the public CRS first, so the caller
//!   can look up every member's TIPLOCs. A member CRS (`SPL`, `SPX`) and any
//!   CRS in no group expand to themselves only: a search or board for
//!   `SPL` stays narrow.
//! - [`StationGroups::same_station`] is symmetric: two CRS codes are one
//!   station when they are equal or share a group. Use it to decide whether
//!   a stop belongs to a requested station, not to widen a lookup.
//! - [`StationGroups::label_of`] is a member's optional label for a board
//!   row at that member ("Thameslink platforms"): `None` for a public CRS,
//!   an unlabelled member and a CRS in no group.
//! - Every input is trimmed and upper-cased first ([`normalize_code`]).
//!
//! The table is tiny and static: load it once at startup
//! ([`StationGroups::load`]) and share the value. The same SQL without the
//! loader is `SELECT member_crs FROM station_crs_groups WHERE group_crs = $1`.
//!
//! Reads `station_crs_groups` (db-grants.yaml: `api`, `notifier`, and
//! `writer` through `read_shared`).
//!
//! # The trip planner
//!
//! [`station_of_crs_from_groups`] turns the groups into
//! `schedule_query::InterchangeData::station_of_crs`, which makes the planner
//! treat a group's members as one station for changes and fixed links (see
//! `schedule_query::station_links_from`; docs/trip-planner-station-groups.md).

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::{Result, bail};
use sqlx::PgPool;

use crate::freshness::normalize_code;
use crate::validate::is_crs_code;

/// The CSV every deployment's table equals: `group_crs,member_crs,role,label`
/// (`label` is empty for no label).
pub const STATION_CRS_GROUPS_CSV: &str = include_str!("../reference-data/station-crs-groups.csv");

/// The `role` of a group's own CRS row.
pub const ROLE_PUBLIC: &str = "public";
/// The `role` of every other member row.
pub const ROLE_MEMBER: &str = "member";

/// The loaded groups. See the module docs for the semantics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StationGroups {
    /// Group CRS -> its members, the public CRS first, the rest sorted.
    members: BTreeMap<String, Vec<String>>,
    /// Every CRS in a group (the public one included) -> its group CRS.
    group_of: HashMap<String, String>,
    /// Member CRS -> its label, for the members that have one.
    labels: HashMap<String, String>,
}

impl StationGroups {
    /// Build from `(group_crs, member_crs, role)` rows, validating the shape
    /// the table's constraints and the validator enforce: three-letter
    /// upper-case CRS codes, a role of `public` or `member`, `public` exactly
    /// where member equals group, one public row per group, and a CRS in at
    /// most one group (which also keeps a public CRS out of other groups).
    /// No row has a label; see [`Self::from_labelled_rows`].
    pub fn from_rows<I, A, B, C>(rows: I) -> Result<Self>
    where
        I: IntoIterator<Item = (A, B, C)>,
        A: AsRef<str>,
        B: AsRef<str>,
        C: AsRef<str>,
    {
        Self::from_labelled_rows(
            rows.into_iter()
                .map(|(group, member, role)| (group, member, role, None::<&str>)),
        )
    }

    /// [`Self::from_rows`] with a fourth, optional label per row. A label is
    /// non-blank, only on a `member` row, and unique within its group;
    /// `None` means no label.
    pub fn from_labelled_rows<I, A, B, C, D>(rows: I) -> Result<Self>
    where
        I: IntoIterator<Item = (A, B, C, Option<D>)>,
        A: AsRef<str>,
        B: AsRef<str>,
        C: AsRef<str>,
        D: AsRef<str>,
    {
        let mut public: HashSet<String> = HashSet::new();
        let mut group_of: HashMap<String, String> = HashMap::new();
        let mut members: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut labels: HashMap<String, String> = HashMap::new();
        let mut group_labels: HashSet<(String, String)> = HashSet::new();
        for (group, member, role, label) in rows {
            let (group, member, role) = (group.as_ref(), member.as_ref(), role.as_ref());
            if ![group, member]
                .iter()
                .all(|c| is_crs_code(c) && c.bytes().all(|b| b.is_ascii_uppercase()))
            {
                bail!("station_crs_groups: {group:?}/{member:?} is not a CRS code");
            }
            let is_public = match role {
                ROLE_PUBLIC => true,
                ROLE_MEMBER => false,
                other => bail!("station_crs_groups: {group}/{member}: unknown role {other:?}"),
            };
            if is_public != (group == member) {
                bail!(
                    "station_crs_groups: {group}/{member}: role {role} but the public row is \
                     the one where the member is the group's own CRS"
                );
            }
            if let Some(previous) = group_of.insert(member.to_owned(), group.to_owned()) {
                bail!("station_crs_groups: {member} is in {previous} and {group}");
            }
            if let Some(label) = label {
                let label = label.as_ref();
                if label.trim().is_empty() || label != label.trim() {
                    bail!("station_crs_groups: {group}/{member}: the label {label:?} is blank");
                }
                if is_public {
                    bail!("station_crs_groups: {group}/{member}: the public row has no label");
                }
                if !group_labels.insert((group.to_owned(), label.to_owned())) {
                    bail!("station_crs_groups: {group}: the label {label:?} is used twice");
                }
                labels.insert(member.to_owned(), label.to_owned());
            }
            if is_public {
                public.insert(group.to_owned());
            }
            members
                .entry(group.to_owned())
                .or_default()
                .push(member.to_owned());
        }
        for (group, list) in &mut members {
            if !public.contains(group) {
                bail!("station_crs_groups: group {group} has no public row");
            }
            // Public CRS first, the others in a stable order.
            list.sort_by(|a, b| (a != group, a).cmp(&(b != group, b)));
        }
        Ok(Self {
            members,
            group_of,
            labels,
        })
    }

    /// The groups in `reference-data/station-crs-groups.csv`, without a
    /// database (tests; a service that cannot reach the table). The header
    /// is `group_crs,member_crs,role,label`, or without `label` (an older
    /// CSV: no labels).
    pub fn from_csv(csv: &str) -> Result<Self> {
        let mut lines = csv.lines().map(str::trim).filter(|l| !l.is_empty());
        let columns = match lines.next() {
            Some("group_crs,member_crs,role") => 3,
            Some("group_crs,member_crs,role,label") => 4,
            _ => bail!(
                "station-crs-groups.csv: the header must be group_crs,member_crs,role[,label]"
            ),
        };
        let mut rows = Vec::new();
        for line in lines {
            let cols: Vec<&str> = line.split(',').map(str::trim).collect();
            if cols.len() != columns {
                bail!("station-crs-groups.csv: expected {columns} columns in {line:?}");
            }
            let label = cols.get(3).copied().filter(|l| !l.is_empty());
            rows.push((cols[0], cols[1], cols[2], label));
        }
        Self::from_labelled_rows(rows)
    }

    /// Read every group from `station_crs_groups`.
    pub async fn load(pool: &PgPool) -> Result<Self> {
        let rows: Vec<(String, String, String, Option<String>)> =
            sqlx::query_as("SELECT group_crs, member_crs, role, label FROM station_crs_groups")
                .fetch_all(pool)
                .await?;
        Self::from_labelled_rows(rows)
    }

    /// Every CRS in a group, the public one included, with its group's
    /// public CRS. In no order.
    pub fn members_and_groups(&self) -> impl Iterator<Item = (&str, &str)> {
        self.group_of
            .iter()
            .map(|(member, group)| (member.as_str(), group.as_str()))
    }

    /// The CRS codes a lookup for `crs` covers: all of the group's members
    /// (public CRS first) when `crs` is a group's public CRS, otherwise just
    /// `crs` itself, normalised. Empty for blank input.
    pub fn expand(&self, crs: &str) -> Vec<String> {
        let crs = normalize_code(crs);
        if crs.is_empty() {
            return Vec::new();
        }
        match self.members.get(&crs) {
            Some(all) => all.clone(),
            None => vec![crs],
        }
    }

    /// The public CRS of the group `crs` belongs to (itself, for a public
    /// CRS), or `None` for a CRS in no group.
    pub fn group_of(&self, crs: &str) -> Option<&str> {
        self.group_of.get(&normalize_code(crs)).map(String::as_str)
    }

    /// The label of the member `crs` for a board row at it ("Thameslink
    /// platforms"), or `None` for a public CRS, a member without a label and
    /// a CRS in no group.
    pub fn label_of(&self, crs: &str) -> Option<&str> {
        self.labels.get(&normalize_code(crs)).map(String::as_str)
    }

    /// Whether `crs` is a group's public CRS.
    pub fn is_group(&self, crs: &str) -> bool {
        self.members.contains_key(&normalize_code(crs))
    }

    /// Whether `a` and `b` are the same station: equal, or in one group.
    /// Symmetric, unlike [`Self::expand`].
    pub fn same_station(&self, a: &str, b: &str) -> bool {
        let (a, b) = (normalize_code(a), normalize_code(b));
        if a.is_empty() || b.is_empty() {
            return false;
        }
        a == b
            || matches!(
                (self.group_of.get(&a), self.group_of.get(&b)),
                (Some(x), Some(y)) if x == y
            )
    }

    /// Every group's public CRS, sorted.
    pub fn groups(&self) -> impl Iterator<Item = &str> {
        self.members.keys().map(String::as_str)
    }
}

/// Member CRS -> public CRS for every grouped CRS (the public CRS maps to
/// itself): [`schedule_query::InterchangeData::station_of_crs`], which turns
/// the trip planner's station grouping on. An empty `groups` gives an empty
/// map, which leaves the planner as it is without grouping.
///
/// ```ignore
/// interchange.station_of_crs = station_of_crs_from_groups(&groups);
/// ```
pub fn station_of_crs_from_groups(groups: &StationGroups) -> HashMap<String, String> {
    groups
        .groups()
        .flat_map(|group| {
            groups
                .expand(group)
                .into_iter()
                .map(move |member| (member, group.to_owned()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seeded() -> StationGroups {
        StationGroups::from_csv(STATION_CRS_GROUPS_CSV).unwrap()
    }

    #[test]
    fn the_planner_map_names_every_member_and_the_public_crs() {
        let g = seeded();
        let map = station_of_crs_from_groups(&g);
        for member in ["STP", "SPL", "SPX"] {
            assert_eq!(map[member], "STP");
        }
        assert_eq!(map["PDX"], "PAD");
        assert!(!map.contains_key("KGX"));
        let members: usize = g.groups().map(|group| g.expand(group).len()).sum();
        assert_eq!(map.len(), members);
        assert!(station_of_crs_from_groups(&StationGroups::default()).is_empty());
        // The planner reads it: St Pancras' three CRS codes are one station.
        let data = schedule_query::InterchangeData {
            station_of_crs: map,
            ..Default::default()
        };
        assert_eq!(
            schedule_query::station_member_crs(&data, "SPX"),
            ["SPL", "SPX", "STP"]
        );
    }

    #[test]
    fn a_group_crs_expands_to_every_member_public_first() {
        let g = seeded();
        assert_eq!(g.expand("STP"), ["STP", "SPL", "SPX"]);
        assert_eq!(g.expand(" stp "), ["STP", "SPL", "SPX"]);
        assert_eq!(g.expand("SFA"), ["SFA", "SDI"]);
        assert_eq!(g.expand("EBD"), ["EBD", "EBF"]);
    }

    #[test]
    fn a_member_or_unknown_crs_stays_narrow() {
        let g = seeded();
        assert_eq!(g.expand("SPL"), ["SPL"]);
        assert_eq!(g.expand("spx"), ["SPX"]);
        assert_eq!(g.expand("KGX"), ["KGX"]);
        assert_eq!(g.expand("  "), Vec::<String>::new());
    }

    #[test]
    fn same_station_is_symmetric_and_group_wide() {
        let g = seeded();
        assert!(g.same_station("STP", "spl"));
        assert!(g.same_station("SPL", "STP"));
        assert!(g.same_station("SPL", "SPX"));
        assert!(g.same_station("KGX", "kgx"));
        assert!(!g.same_station("SPL", "SDI"));
        assert!(!g.same_station("KGX", "STP"));
        assert!(!g.same_station("", ""));
    }

    #[test]
    fn group_lookups() {
        let g = seeded();
        assert_eq!(g.group_of("SPX"), Some("STP"));
        assert_eq!(g.group_of("STP"), Some("STP"));
        assert_eq!(g.group_of("KGX"), None);
        assert!(g.is_group("stp"));
        assert!(!g.is_group("SPL"));
        assert_eq!(
            g.groups().collect::<Vec<_>>(),
            [
                "EBD", "GLC", "GLQ", "HHY", "LIV", "LPY", "LST", "LVC", "MRF", "PAD", "RDG", "SFA",
                "STP", "TAM", "WIJ", "ZFD", "ZLW"
            ]
        );
    }

    #[test]
    fn the_platform_set_groups_are_seeded() {
        let g = seeded();
        assert_eq!(g.expand("PAD"), ["PAD", "PDX"]);
        assert_eq!(g.expand("LPY"), ["LPY", "ALE"]);
        assert_eq!(g.expand("PDX"), ["PDX"]);
        let mut wij = g.expand("WIJ");
        wij.sort();
        assert_eq!(wij, ["WIJ", "WJH", "WJL"]);
        // The Wirral loop's Liverpool platforms belong to two stations:
        // LVL is Lime Street low level, XLV is Central's loop platform.
        assert_eq!(g.expand("LIV"), ["LIV", "LVL"]);
        assert_eq!(g.expand("LVC"), ["LVC", "XLV"]);
        assert_eq!(g.expand("MRF"), ["MRF", "XMR"]);
        assert_eq!(g.expand("LVL"), ["LVL"]);
        assert!(g.same_station("LIV", "LVL"));
        assert!(g.same_station("XLV", "LVC"));
        assert!(!g.same_station("LIV", "XLV"));
        assert!(!g.same_station("LVL", "XLV"));
        assert!(!g.same_station("LIV", "LVC"));
    }

    #[test]
    fn the_shape_is_enforced() {
        let bad = |rows: &[(&str, &str, &str)]| StationGroups::from_rows(rows.iter().copied());
        assert!(bad(&[("STP", "STP", "public"), ("STP", "SPL", "member")]).is_ok());
        // Lowercase, long, unknown role.
        assert!(bad(&[("stp", "stp", "public")]).is_err());
        assert!(bad(&[("STPX", "STPX", "public")]).is_err());
        assert!(bad(&[("STP", "STP", "other")]).is_err());
        // Role against the self row.
        assert!(bad(&[("STP", "STP", "member")]).is_err());
        assert!(bad(&[("STP", "SPL", "public")]).is_err());
        // No public row.
        assert!(bad(&[("STP", "SPL", "member")]).is_err());
        // A member in two groups, and a public CRS inside another group.
        assert!(
            bad(&[
                ("STP", "STP", "public"),
                ("STP", "SPL", "member"),
                ("SFA", "SFA", "public"),
                ("SFA", "SPL", "member"),
            ])
            .is_err()
        );
        assert!(
            bad(&[
                ("STP", "STP", "public"),
                ("SFA", "SFA", "public"),
                ("SFA", "STP", "member"),
            ])
            .is_err()
        );
    }

    #[test]
    fn the_csv_header_and_columns_are_checked() {
        assert!(StationGroups::from_csv("a,b,c\nSTP,STP,public\n").is_err());
        assert!(StationGroups::from_csv("group_crs,member_crs,role\nSTP,STP\n").is_err());
        assert!(
            StationGroups::from_csv("group_crs,member_crs,role,label\nSTP,STP,public\n").is_err()
        );
    }

    #[test]
    fn labels_come_from_member_rows_only() {
        let g = seeded();
        assert_eq!(g.label_of("SPL"), Some("Thameslink platforms"));
        assert_eq!(g.label_of(" spx "), Some("International platforms"));
        assert_eq!(g.label_of("SDI"), Some("International platforms"));
        assert_eq!(g.label_of("EBF"), Some("International platforms"));
        assert_eq!(g.label_of("HII"), Some("Overground platforms"));
        // A public CRS, an unlabelled member and a CRS in no group.
        assert_eq!(g.label_of("STP"), None);
        assert_eq!(g.label_of("RDZ"), None);
        assert_eq!(g.label_of("PDX"), None);
        assert_eq!(g.label_of("KGX"), None);
        assert_eq!(g.label_of(""), None);
        // Labels leave expansion and station identity alone.
        assert_eq!(g.expand("STP"), ["STP", "SPL", "SPX"]);
        assert!(g.same_station("SPL", "SPX"));
    }

    #[test]
    fn an_old_csv_or_unlabelled_rows_load_without_labels() {
        let old = "group_crs,member_crs,role\nSTP,STP,public\nSTP,SPL,member\n";
        let g = StationGroups::from_csv(old).unwrap();
        assert_eq!(g.expand("STP"), ["STP", "SPL"]);
        assert_eq!(g.label_of("SPL"), None);
        let g =
            StationGroups::from_rows([("STP", "STP", "public"), ("STP", "SPL", "member")]).unwrap();
        assert_eq!(g.label_of("SPL"), None);
        // An empty label column cell is no label.
        let g = StationGroups::from_csv(
            "group_crs,member_crs,role,label\nSTP,STP,public,\nSTP,SPL,member,\n",
        )
        .unwrap();
        assert_eq!(g.label_of("SPL"), None);
    }

    #[test]
    fn label_shape_is_enforced() {
        let rows = |r: &[(
            &'static str,
            &'static str,
            &'static str,
            Option<&'static str>,
        )]| { StationGroups::from_labelled_rows(r.iter().copied()) };
        let base = ("STP", "STP", "public", None);
        assert!(rows(&[base, ("STP", "SPL", "member", Some("Thameslink platforms"))]).is_ok());
        assert!(rows(&[base, ("STP", "SPL", "member", Some(""))]).is_err());
        assert!(rows(&[base, ("STP", "SPL", "member", Some("  "))]).is_err());
        assert!(rows(&[base, ("STP", "SPL", "member", Some(" Low level"))]).is_err());
        // The public row takes no label.
        assert!(
            rows(&[
                ("STP", "STP", "public", Some("Main")),
                ("STP", "SPL", "member", None)
            ])
            .is_err()
        );
        // One label twice in a group; the same label in two groups is fine.
        assert!(
            rows(&[
                base,
                ("STP", "SPL", "member", Some("Low level")),
                ("STP", "SPX", "member", Some("Low level")),
            ])
            .is_err()
        );
        assert!(
            rows(&[
                base,
                ("STP", "SPL", "member", Some("Low level")),
                ("SFA", "SFA", "public", None),
                ("SFA", "SDI", "member", Some("Low level")),
            ])
            .is_ok()
        );
    }

    /// Every seed migration, in order: the CSV is their union.
    const SEED_MIGRATIONS: [&str; 4] = [
        include_str!("../migrations/20261129100000_station_crs_groups.sql"),
        include_str!("../migrations/20261129120000_station_crs_groups_platform_sets.sql"),
        include_str!("../migrations/20261129140000_station_crs_groups_liverpool.sql"),
        include_str!("../migrations/20261129150000_station_crs_groups_label.sql"),
    ];

    /// The migrations' seeds and the CSV are the same rows: the three-column
    /// `INSERT` tuples are the groups, the two-column `(member, label)`
    /// tuples of the label migration are the labels.
    #[test]
    fn the_migration_seeds_equal_the_csv() {
        let mut seed: Vec<String> = Vec::new();
        let mut labels: BTreeMap<String, String> = BTreeMap::new();
        for line in SEED_MIGRATIONS.iter().flat_map(|sql| sql.lines()) {
            let l = line.trim().trim_end_matches([',', ';']);
            let Some(l) = l.strip_prefix('(').and_then(|l| l.strip_suffix(')')) else {
                continue;
            };
            if !l.starts_with('\'') {
                continue;
            }
            let cols: Vec<&str> = l.split(',').map(|c| c.trim().trim_matches('\'')).collect();
            match cols.as_slice() {
                [group, member, role] => seed.push(format!("{group},{member},{role}")),
                [member, label] => {
                    assert!(
                        labels
                            .insert((*member).to_owned(), (*label).to_owned())
                            .is_none(),
                        "{member} is labelled twice"
                    );
                }
                other => panic!("unexpected seed tuple {other:?}"),
            }
        }
        let mut csv: Vec<String> = Vec::new();
        let mut csv_labels: BTreeMap<String, String> = BTreeMap::new();
        for line in STATION_CRS_GROUPS_CSV.lines().skip(1).map(str::trim) {
            if line.is_empty() {
                continue;
            }
            let cols: Vec<&str> = line.split(',').collect();
            let [group, member, role, label] = cols.as_slice() else {
                panic!("expected 4 columns in {line:?}");
            };
            csv.push(format!("{group},{member},{role}"));
            if !label.is_empty() {
                csv_labels.insert((*member).to_owned(), (*label).to_owned());
            }
        }
        seed.sort();
        csv.sort();
        assert_ne!(csv.len(), 0);
        assert_eq!(seed, csv);
        assert_ne!(csv_labels.len(), 0);
        assert_eq!(labels, csv_labels);
    }
}

#[cfg(test)]
mod db_tests {
    use sqlx::PgPool;

    use super::*;

    #[sqlx::test(migrations = "./migrations")]
    #[ignore = "needs DATABASE_URL (a role that can create databases)"]
    async fn the_table_loads_and_equals_the_csv(pool: PgPool) {
        let loaded = StationGroups::load(&pool).await.unwrap();
        assert_eq!(
            loaded,
            StationGroups::from_csv(STATION_CRS_GROUPS_CSV).unwrap()
        );
        assert_eq!(loaded.expand("STP"), ["STP", "SPL", "SPX"]);
        assert_eq!(loaded.expand("SPL"), ["SPL"]);
        assert_eq!(loaded.label_of("SPL"), Some("Thameslink platforms"));
        assert_eq!(loaded.label_of("STP"), None);
        assert_eq!(loaded.label_of("RDZ"), None);
    }

    #[sqlx::test(migrations = "./migrations")]
    #[ignore = "needs DATABASE_URL (a role that can create databases)"]
    async fn the_label_column_is_nullable_text_and_the_seed_is_idempotent(pool: PgPool) {
        // The public rows carry no label; re-running the seed's UPDATE keeps
        // an existing label and fills only NULLs.
        let public_labels: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM station_crs_groups WHERE role = 'public' AND label IS NOT NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(public_labels, 0);
        sqlx::query("UPDATE station_crs_groups SET label = 'Kept' WHERE member_crs = 'SPL'")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::raw_sql(include_str!(
            "../migrations/20261129150000_station_crs_groups_label.sql"
        ))
        .execute(&pool)
        .await
        .unwrap();
        let loaded = StationGroups::load(&pool).await.unwrap();
        assert_eq!(loaded.label_of("SPL"), Some("Kept"));
        assert_eq!(loaded.label_of("SPX"), Some("International platforms"));
    }

    #[sqlx::test(migrations = "./migrations")]
    #[ignore = "needs DATABASE_URL (a role that can create databases)"]
    async fn the_constraints_hold(pool: PgPool) {
        let insert = |g: &'static str, m: &'static str, r: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query("INSERT INTO station_crs_groups VALUES ($1, $2, $3)")
                    .bind(g)
                    .bind(m)
                    .bind(r)
                    .execute(&pool)
                    .await
            }
        };
        // A member of two groups, a public CRS as another group's member,
        // a second public row, a bad role, a bad CRS, a role that
        // disagrees with the row.
        assert!(insert("SFA", "SPL", "member").await.is_err());
        assert!(insert("SFA", "STP", "member").await.is_err());
        assert!(insert("STP", "STP", "public").await.is_err());
        assert!(insert("KGX", "KGX", "other").await.is_err());
        assert!(insert("kgx", "kgx", "public").await.is_err());
        assert!(insert("KGX", "KGE", "public").await.is_err());
        assert!(insert("KGX", "KGX", "member").await.is_err());
        // A well-formed new group is accepted.
        assert!(insert("KGX", "KGX", "public").await.is_ok());
        assert!(insert("KGX", "KGE", "member").await.is_ok());
    }
}
