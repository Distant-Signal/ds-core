SET LOCAL lock_timeout = '5s';

-- -------------------------------------------------------------------------
-- Station CRS groups, an optional per-member label (DS-638). A board for a
-- group's public CRS shows rows at every member; the api names the member a
-- row is at (`stationLabel`) from the CORPUS names where they carry a
-- marker. Some members' names say nothing (SPL and SPX are both "ST PANCRAS
-- INTERNATIONAL"; HII has its parent's name), so the label is kept here, in
-- the one table that already says which member is which. NULL means no
-- label; the public (self) row never has one.
--
-- Labels, from the 2026-11-30 timetable (the platforms each TIPLOC's calls
-- use and the operators calling) and the vendored CRS names:
--
--   SPL  Thameslink platforms     STPXBOX: platforms A and B, Thameslink only
--   SPX  International platforms  STPANCI: platforms 7 to 10, Eurostar only
--   SDI  International platforms  STFORDI, against STFODOM (domestic)
--   EBF  International platforms  EBSFLTI, against EBSFDOM (domestic)
--   HII  Overground platforms     HIGHBYA: platforms 7 and 8, London
--                                 Overground only (HHY's own TIPLOC is
--                                 Great Northern only)
--
-- SDI and EBF have no calls in the current timetable (no Eurostar there);
-- their label rests on the TIPLOC names pairing "international" with
-- "(domestic)" as STPANCI and STPADOM do. RDZ stays NULL: its TIPLOC
-- (RDNG4AB) carries platforms 4, 5 and 6, not just "4A and 4B" as its
-- vendored name says.
--
-- Additive only (a nullable column and an UPDATE of rows that have no
-- label): an expand migration, safe for every deployed version, whose
-- loader ignores a column it does not select. Idempotent (re-running keeps
-- an existing label); the CSV (reference-data/station-crs-groups.csv) holds
-- the same labels in its `label` column.
-- -------------------------------------------------------------------------
ALTER TABLE station_crs_groups ADD COLUMN IF NOT EXISTS label TEXT;

COMMENT ON COLUMN station_crs_groups.label IS
    'Optional sentence-case label for a member row on a group board (for example "Thameslink platforms"); NULL when the member names say enough, and for the public row.';

UPDATE station_crs_groups AS g
SET label = v.label
FROM (VALUES
    ('SPL', 'Thameslink platforms'),
    ('SPX', 'International platforms'),
    ('SDI', 'International platforms'),
    ('EBF', 'International platforms'),
    ('HII', 'Overground platforms')
) AS v (member_crs, label)
WHERE g.member_crs = v.member_crs
  AND g.role = 'member'
  AND g.label IS NULL;
