SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- Station CRS groups, the Liverpool underground platform sets (DS-638).
-- The second seed (20261129120000_station_crs_groups_platform_sets.sql)
-- left LVL and XLV out, reading them as one set of trains under two codes.
-- They are two stations: the Wirral line's loop trains call at both in turn
-- (James Street, Moorfields, Lime Street low level, Liverpool Central, back
-- to James Street; 2W10 on 2026-11-30 at 09:21, 09:23 and 09:25), so every
-- loop train appears at each. Each is the loop platform of one named
-- station with its own TIPLOC, which `tiploc_crs` maps to that CRS:
--
--   LIV  Liverpool Lime Street: LVL (LVRPLSL, low level, the Wirral loop)
--   LVC  Liverpool Central: XLV (LVRPLCL, the Wirral loop platform; LVC's
--        own TIPLOC LVRPLCH is the Northern line platforms)
--   MRF  Moorfields: XMR (MORFNL, the Northern line platforms; MRF's own
--        TIPLOC MORFLDS is the Wirral loop platform)
--
-- The line catalogue's crs_aliases already say the same (XLV = "LVC" and
-- LVL = "LIV" in merseyrail-wirral.toml, XMR = "MRF" in
-- merseyrail-northern.toml). Without these groups a lookup for LIV misses
-- the Wirral line, and lookups for LVC and MRF miss one of their two lines.
--
-- Same shape and invariants as the first seed (a self row with role
-- 'public' per group, a CRS in at most one group). Idempotent; the CSV
-- (reference-data/station-crs-groups.csv) is the union of every seed.
-- Additive only (rows in an existing table): an expand migration, safe for
-- every deployed version.
-- -------------------------------------------------------------------------
INSERT INTO station_crs_groups (group_crs, member_crs, role) VALUES
    ('LIV', 'LIV', 'public'),
    ('LIV', 'LVL', 'member'),
    ('LVC', 'LVC', 'public'),
    ('LVC', 'XLV', 'member'),
    ('MRF', 'MRF', 'public'),
    ('MRF', 'XMR', 'member')
ON CONFLICT DO NOTHING;
