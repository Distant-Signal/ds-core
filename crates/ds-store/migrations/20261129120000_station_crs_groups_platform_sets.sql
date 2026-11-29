SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- Station CRS groups, the platform-set sub-codes (DS-638). The first seed
-- (20261129100000_station_crs_groups.sql) merged three stations that have
-- several CRS codes. This adds the timetable's platform-level sub-codes of
-- ONE named station: the Elizabeth line platforms, the low and high level
-- platform sets, and the platform pseudo-codes. Each member has its own
-- TIPLOC that `tiploc_crs` maps to the member's CRS, and the timetable calls
-- at it, so a board for the public CRS missed those trains.
--
--   PAD  London Paddington: PDX (PADTLL, Elizabeth line)
--   ZFD  Farringdon: FDX (FRNDXR, Elizabeth line)
--   ZLW  Whitechapel: WHX (WCHAPXR, Elizabeth line)
--   LST  London Liverpool Street: LSX (LIVSTLL, Elizabeth line)
--   LPY  Liverpool South Parkway: ALE (ALERTN, high level)
--   GLC  Glasgow Central: GCL (GLGCLL, low level)
--   GLQ  Glasgow Queen Street: GQL (GLGQLL, low level)
--   HHY  Highbury & Islington: HII (HIGHBYA, North London line platforms)
--   WIJ  Willesden Junction: WJL (WLSDNJL, low level), WJH (WLSDJHL,
--        high level)
--   RDG  Reading: RDZ (RDNG4AB, platforms 4A and 4B)
--   TAM  Tamworth: TAH (TMWTHHL, high level)
--
-- Not grouped: LVL and XLV (Liverpool Lime Street low level and Liverpool
-- Central Wirral platforms: the same Wirral line trains under two codes,
-- and the line catalogue maps XLV to LVC, a different station from LIV).
-- See reference-data/README.md.
--
-- Same shape and invariants as the first seed (a self row with role
-- 'public' per group, a CRS in at most one group). Idempotent; the CSV
-- (reference-data/station-crs-groups.csv) is the union of both seeds.
-- Additive only (rows in an existing table): an expand migration, safe for
-- every deployed version.
-- -------------------------------------------------------------------------
INSERT INTO station_crs_groups (group_crs, member_crs, role) VALUES
    ('PAD', 'PAD', 'public'),
    ('PAD', 'PDX', 'member'),
    ('ZFD', 'ZFD', 'public'),
    ('ZFD', 'FDX', 'member'),
    ('ZLW', 'ZLW', 'public'),
    ('ZLW', 'WHX', 'member'),
    ('LST', 'LST', 'public'),
    ('LST', 'LSX', 'member'),
    ('LPY', 'LPY', 'public'),
    ('LPY', 'ALE', 'member'),
    ('GLC', 'GLC', 'public'),
    ('GLC', 'GCL', 'member'),
    ('GLQ', 'GLQ', 'public'),
    ('GLQ', 'GQL', 'member'),
    ('HHY', 'HHY', 'public'),
    ('HHY', 'HII', 'member'),
    ('WIJ', 'WIJ', 'public'),
    ('WIJ', 'WJL', 'member'),
    ('WIJ', 'WJH', 'member'),
    ('RDG', 'RDG', 'public'),
    ('RDG', 'RDZ', 'member'),
    ('TAM', 'TAM', 'public'),
    ('TAM', 'TAH', 'member')
ON CONFLICT DO NOTHING;
