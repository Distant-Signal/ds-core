# Trip planner station groups (DS-638)

A station group is one public CRS standing for several physical stations
that each have a CRS of their own (St Pancras International: `STP`, with
`SPL` for the Thameslink platforms and `SPX` for the international ones).
The `station_crs_groups` table holds them (`ds_store::station_groups`).

The planner's interchange layer (`schedule_query::interchange`) knows only
changes inside one CRS, so a change between `STP` and `SPL` trains is not
offered. Grouping is off unless the caller turns it on.

## Turning it on

A caller (ds-api, behind its `TRIP_PLAN_STATION_GROUPS` flag, off by
default) fills one field when it builds its `InterchangeData`:

```rust
let groups = ds_store::station_groups::StationGroups::load(&pool).await?;
interchange.station_of_crs =
    ds_store::station_groups::station_of_crs_from_groups(&groups);
```

The map is member CRS -> public CRS and includes the public CRS itself.
Empty (the default), every lookup is exactly what it was.

## What changes

- `sibling_tiplocs`: every TIPLOC of every CRS in the group, own-CRS ones
  first. The change costs the boarded TIPLOC's own change time
  (`tiploc_crs.change_time_minutes`: 15 at `STPX`, `STPADOM` and
  `STPXBOX`, 35 at `STPANCI`) plus the caller's `change_extra`.
- `station_links_from(data, crs)`: the union of the members' fixed links,
  sorted and de-duplicated, minus links inside the group (`SPX` -> `STP`
  walk 1: the change time already covers it). `links_in_lookup_order`,
  `fixed_links_from(_where)` and `fixed_link_between(_where)` use it for a
  grouped CRS, so a Thameslink departure finds the main-line station's Tube
  and transfer links.
- `station_member_crs(data, crs)`: the group's CRS codes (sorted).

## What does not

- A link's destination is exact: `to_crs` resolves through
  `crs_to_tiplocs[to_crs]`. Arriving at `SPX` by link lands on `STPANCI`; a
  later boarding reaches the other members through the siblings.
- `fixed_links_between` and `fixed_links_from_crs` stay per CRS. A reverse
  (arrive-by) search that indexes links by destination builds it from
  `station_links_from` of each CRS.
- Avoid and narrow semantics (a search for `SPL` only) are the caller's.

## Compatibility

`InterchangeData::station_of_crs` is a new public field: code that builds
the struct by literal without `..Default::default()` stops compiling, so
the next release is a minor bump (0.x). Nothing else changes signature.
