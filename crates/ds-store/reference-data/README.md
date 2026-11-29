# Reference data for `ds-store`: sources and terms

The code in this repository is licensed AGPL-3.0-or-later (`LICENSE`).
Some files here are derived from upstream data, which stays under its own
terms. This file lists each file's source and terms (repo split spec §6,
"Data is separate from code"). The site credits the same sources on
`/attribution` (`frontend/components/OpenDataAttribution.tsx`). The other
reference data files, and their terms, are listed in `reference-data/README.md`.

| File | Source | Terms |
|---|---|---|
| `delay-attribution-reasons.tsv` | Network Rail, "Historic Delay Attribution Glossary" (2021-08-11). Provenance: the file's header and `docs/trust-reason-codes.md`. | Open Government Licence v3.0 (operator decision of 2026-09-27). Contains information of Network Rail Infrastructure Limited. |
| `station-crs-groups.csv` | Hand-kept (DS-638): the public CRS of a station that has several CRS codes and the member codes it stands for (`STP` over `SPL` and `SPX`, `SFA` over `SDI`, `EBD` over `EBF`, and the platform-set sub-codes of one station, below). Seeds `station_crs_groups`. | Facts about CRS codes; no upstream text. |

## `station-crs-groups.csv`

Columns `group_crs,member_crs,role`: a row for every member of a group,
including the group's own CRS, whose row has role `public`. A lookup for a
group's CRS expands to every member's TIPLOCs; a lookup for a member's own
CRS stays narrow (one-way). A CRS is in at most one group, so a public CRS is
never another group's member.

The groups: the three multi-station ones (`STP` over `SPL` and `SPX`, `SFA`
over `SDI`, `EBD` over `EBF`; migration `20261129100000`) and the
platform-set sub-codes of one named station (migration `20261129120000`):
`PAD` over `PDX`, `ZFD` over `FDX`, `ZLW` over `WHX`, `LST` over `LSX` (the
Elizabeth line platforms), `LPY` over `ALE`, `GLC` over `GCL`, `GLQ` over
`GQL`, `HHY` over `HII`, `WIJ` over `WJL` and `WJH`, `RDG` over `RDZ`, `TAM`
over `TAH`; and Liverpool's underground platform sets (migration
`20261129140000`): `LIV` over `LVL` (Lime Street low level), `LVC` over
`XLV` (Central's Wirral loop platform) and `MRF` over `XMR` (Moorfields'
Northern line platforms). A sub-code belongs only where the timetable gives
one named station a second CRS and TIPLOC for a platform set. `LVL` and
`XLV` are two stations, not one: every Wirral loop train calls at Lime
Street low level and then at Central, so both codes carry the same trains.

To change it, add a migration that inserts or updates `station_crs_groups`
and edit the CSV in the same PR: `ds_store::station_groups`' DB test checks the
migrated table equals the CSV (its no-database test checks the CSV against
every seed migration in order, so add the new migration to its
`SEED_MIGRATIONS`), and `line-catalogue-validator` checks the shape
and that every CRS is in `reference-data/crs-tiploc.csv` (run as part of
`cargo run -p line-catalogue-validator`). Read it with
`ds_store::station_groups::StationGroups::load` (`expand`, `same_station`,
`group_of`).
