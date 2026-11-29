SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- Station CRS groups (DS-638): one public CRS that stands for several
-- physical stations that each have their own CRS and TIPLOCs. A search or
-- board for the public CRS covers every member's TIPLOCs; a search for a
-- member's own CRS stays narrow (the expansion is one-way).
--
--   STP  St Pancras International: members SPL (Thameslink, TIPLOC
--        STPXBOX) and SPX (international platforms, TIPLOC STPANCI)
--   SFA  Stratford International: member SDI
--   EBD  Ebbsfleet International: member EBF
--
-- Shape: a row for EVERY member including the group's own CRS, whose row
-- has role 'public' (member_crs = group_crs). So the api expands with one
-- query, `SELECT member_crs FROM station_crs_groups WHERE group_crs = $1`,
-- which returns the whole station including the public CRS itself, and
-- returns nothing for a member CRS (it is never a group_crs), so a member
-- lookup falls back to itself. Without the self row the caller would have to
-- union the group CRS back in.
--
-- The invariants need no trigger:
--   - a CRS is in at most one group, and a group's public CRS is never a
--     member of another group: UNIQUE (member_crs) (the public CRS is its
--     own member row);
--   - exactly one public row per group: the partial unique index;
--   - role is 'public' exactly when member_crs = group_crs: the CHECK.
-- "Every group has a public row" is not expressible as a constraint without
-- a trigger; ds_store::station_groups::StationGroups::from_rows and
-- line-catalogue-validator check it against reference-data's CSV, which
-- this seed must equal (a ds-store test compares them).
--
-- Reference data written only by migrations (seeded here, changed by a
-- later migration that edits the CSV too); no service writes it. The CRS
-- columns carry no foreign key: there is no CRS master table
-- (`stations` is the feed snapshot, `tiploc_crs` the crosswalk). The
-- primary key (group_crs, member_crs) serves lookups by group_crs and
-- the unique constraint serves lookups by member_crs, so no further index.
--
-- Additive only (a new table, nothing existing changes): an expand
-- migration, safe for every deployed version.
-- -------------------------------------------------------------------------
CREATE TABLE station_crs_groups (
    group_crs  TEXT NOT NULL CHECK (group_crs ~ '^[A-Z]{3}$'),
    member_crs TEXT NOT NULL CHECK (member_crs ~ '^[A-Z]{3}$'),
    role       TEXT NOT NULL CHECK (role IN ('public', 'member')),
    PRIMARY KEY (group_crs, member_crs),
    CONSTRAINT station_crs_groups_member_crs_key UNIQUE (member_crs),
    CONSTRAINT station_crs_groups_role_shape
        CHECK ((role = 'public') = (member_crs = group_crs))
);

CREATE UNIQUE INDEX station_crs_groups_one_public
    ON station_crs_groups (group_crs)
    WHERE role = 'public';

COMMENT ON TABLE station_crs_groups IS
    'Station CRS groups: group_crs is the public CRS, member_crs every CRS it stands for (itself too, role public). One-way: expand a group_crs, never a member.';

INSERT INTO station_crs_groups (group_crs, member_crs, role) VALUES
    ('STP', 'STP', 'public'),
    ('STP', 'SPL', 'member'),
    ('STP', 'SPX', 'member'),
    ('SFA', 'SFA', 'public'),
    ('SFA', 'SDI', 'member'),
    ('EBD', 'EBD', 'public'),
    ('EBD', 'EBF', 'member')
ON CONFLICT DO NOTHING;
