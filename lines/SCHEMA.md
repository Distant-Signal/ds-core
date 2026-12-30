# Line Definition Schema

Each file under `lines/` defines one National Rail "line" — the user-facing
unit a status will be reported against. Files are TOML, one line per file,
named `<id>.toml`; ids are unique (both enforced by
`line-catalogue-validator`).

## Fields

| Field | Type | Required | Notes |
|-------|------|----------|-------|
| `id` | string | yes | Stable, lowercase, hyphenated. Used in URLs. Never change once published. |
| `name` | string | yes | Display name. Change freely. |
| `mode` | string | yes | Always `national-rail` for now. Reserved for future use. |
| `category` | string | yes | One of `main-line`, `commuter`, `regional`, `operator`. Descriptive only: shown on the line's page and returned by the lines API; no status logic branches on it. (`custom` is reserved for user-created custom lines.) |
| `operators` | list[string] | yes | ATOC codes of TOCs whose services define this line. |
| `stations` | list[Station] | yes | Ordered list of CRS codes from one end to the other. |
| `sample_stations` | list[string] | no | CRS codes to poll for LDBWS sampling. Each must be one of this line's own `[[stations]]` (enforced by `line-catalogue-validator`). |
| `match_keywords` | list[string] | no | Free-text keywords for matching Knowledgebase incidents. Case-insensitive, whole words: "LNER" matches "LNER's" but not "vulnerable", "Northern line" not "Northern lines". A keyword edge that is punctuation needs no word boundary there. A keyword that is also an operator's name must be in `OPERATOR_NAMES` (`crates/common/src/matcher.rs`; a test checks), so that naming the operator does not make a notice this line's alone. |
| `excluded_keywords` | list[string] | no | Vetoes a Knowledgebase incident match when the summary names one, with the same whole-word rule. |
| `severity_overrides` | dict | no | Per-line threshold overrides. |
| `full_coverage_enabled` | bool | no | Opts the line into full-coverage (TRUST-vs-schedule) statistics. Defaults to `false`; the chart's `aggregator.fullCoverageEnabledDefault`/`api.fullCoverageEnabledDefault` (both `true` by default) enable it for every line regardless. |
| `destination_crs_filter` | list[string] | no | When inferring from LDBWS, only count services whose `destination_crs` is in this list. Use this to disambiguate at shared trunk stations. Entries are service destinations, so they may lie beyond this line's own stations, but each must be a real CRS (enforced by `line-catalogue-validator`). |
| `headcode_prefixes` | list[string] | no | Same idea, but matches against the service's headcode. |
| `trunk_for` | list[string] | no | Ids of other lines this line is the trunk of. Train membership (below) makes a train a `line` member here when its best-fit line is one of these: an LNER Leeds train is one of `lner-ecml`'s own trains between King's Cross and Doncaster. Each id must exist and share an operator with this line (enforced by `line-catalogue-validator`). |
| `crs_aliases` | table (CRS → CRS) | no | CIF CRS codes that count as one of this line's own stations for schedule membership only (and for `scripts/generate-pass-through.py`, which follows the same trains). The timetable gives some platforms their own TIPLOC and CRS (the Elizabeth line's `PADTLL` is `PDX`, not `PAD`; Thameslink's `STPXBOX` is `SPL`, not `STP`). Station pages, boards, LDBWS sampling and the incident matcher keep the catalogue CRS. Each key must be a real CRS that is not already one of the line's stations; each value must be one of them (enforced by `line-catalogue-validator`). Written as a `[crs_aliases]` table, e.g. `PDX = "PAD"`. |
| `opens` | string (`"YYYY-MM-DD"`) | no | The London date the line opens to the public, for a line defined before its route opens. Until that date every service leaves the line out; from it, the line is like any other. Only a line has one, never a `[[stations]]` entry. See "Lines that have not opened" below. |

## Station object

```toml
[[stations]]
crs = "EUS"        # required
tiploc = "EUSTON"  # optional, documentation/display only -- see note below
role = "terminus"  # optional: terminus | major | minor | junction
segment = "swr-trunk-waterloo"  # optional but strongly recommended
```

`tiploc` is **purely documentation/display metadata**. It is not required
for correctness and does not gate whether a station (or its whole line)
participates in schedule matching or `schedule_line_population` publishing
-- both of those now resolve real TIPLOCs from the CIF-derived `stanox_crs`
table at runtime, independent of this field (fixed 2026-09-09; previously a
station or even an entire line with no `tiploc` set here was silently
excluded from schedule matching, which is why this field used to be
described as more important than it is). Feel free to add it for a human
reader's benefit, but there is no need to add or backfill it just to make a
new station or line "work."

## Segments

A `segment` groups consecutive stations into a named section of track. The
same segment name appearing in **multiple line definitions** marks that
section as a *shared trunk*. The matcher uses this to decide whether an
incident at a station is exclusive to one line or affects every line that
shares the trunk.

### Shared-trunk rule of thumb

A junction station belongs to the **shared trunk** segment, not the exclusive
segment. The exclusive segment starts at the *next* station after the junction.

For example, on SWR:

```
WAT - CLJ - WIM - SUR - WOK | BSK - WIN - SOU | BCU | BMH - POO - WEY
[---------- (1) -----------] [----- (2) -----]  (3)  [---- (2) -----]

(1) swr-trunk-waterloo   (2) swr-swml-south   (3) swr-brockenhurst-junction
```

(Simplified: `lines/swr-south-west-main.toml` has a few more stations.)

WOK is on `swr-trunk-waterloo` (shared with Portsmouth Direct, Alton and
the other SWR routes out of Waterloo).
The South West Main Line's exclusive segment starts at BSK (Basingstoke).
BCU (Brockenhurst), where the Lymington branch leaves, is a junction too, so
it has its own narrow shared segment, `swr-brockenhurst-junction`, used by
both `swr-south-west-main.toml` and `swr-lymington-branch.toml`. The
stations either side of it stay on the exclusive `swr-swml-south`.

This way an incident at Woking propagates to every line using
`swr-trunk-waterloo` as a "shared trunk" event, an incident at Brockenhurst
reaches the South West Main and the Lymington branch, and an incident
anywhere else from Basingstoke south stays local to the South West Main.

Basingstoke (BSK) follows the same rule: the South West Main Line, the
West of England line and CrossCountry's south-coast route all run through
it, so it carries the narrow shared segment `swr-basingstoke-junction` in
all three files, and each line's exclusive segment starts at the next
station. CrossCountry calls at Brockenhurst too, on
`swr-brockenhurst-junction`.

The same track gets the same segment name in every file that runs over it,
even where one line's trains pass stations the other calls at
(`swr-trunk-waterloo` is shared by lines that skip most of its stations):
an incident on that track affects both. Two routes that only meet at a
station share a narrow junction segment there, nothing more.

### Checked by the validator

`line-catalogue-validator` reports three shapes that break this, each
keyed in `lines/segment-sharing-baseline.txt`:

- `exclusive-on-several-lines`: a station on a single-user segment in two
  or more files, so "exclusive" to each of them;
- `junction-on-exclusive-segment`: a `role = "junction"` station another
  line also lists, on a single-user segment;
- `single-user-shared-segment`: a segment with `junction`, `trunk` or
  `approach` in its name that only one line uses.

The baseline holds the violations the catalogue had when the check
landed (2026-11); some are deliberate (two physically separate routes that
share a station building). A violation not in the baseline fails the
build, and so does a baselined one that no longer occurs, so fixing one
means deleting its line. After review, a deliberate new one is added with
`cargo run -p line-catalogue-validator -- --write-segment-baseline`.

## Train membership (which trains are a line's own)

`schedule-reference` publishes, per line and day, every schedule touching
one of the line's stations (its *population*), and tags each one with a
`scope` (design: `docs/superpowers/specs/2026-10-06-line-membership-design.md`):

- `line`: one of the line's own trains. It runs at least two consecutive
  catalogue stations along the line's route (a *run*), is run by one of
  `operators`, and either runs wholly on the line, spans at least 75% of
  its stations, has this line as its best fit among its operator's lines,
  or has a best-fit line listed in this line's `trunk_for`.
- `shared`: has a run but is not one of the line's own trains (another
  operator along the same track, or the operator's train for another line).
- `touch`: only touches the line (a hub call, a crossing). Line pages ask
  for `scope=line,shared`; touch-only trains stay in the population for
  schedule matching, movement correlation and Delay Repay.

What this needs from the catalogue: accurate `operators`, stations in
route order, `crs_aliases` where the timetable uses a sub-CRS, and
`trunk_for` on a trunk line whose operator also has branch lines.

## Severity tuning

Default thresholds live in `common::Defaults` (`crates/common/src/lib.rs`).
A line can override any of them:

```toml
[severity_overrides]
minor_delays_pct = 0.30       # default 0.25
reduced_service_pct = 0.40    # default 0.25 (cancellations)
delay_threshold_minutes = 10  # default 5
```

Tune these for lines whose normal operation differs from typical. A rural
line with one train per hour needs different thresholds from the WCML.

## Worked example

See `wcml.toml` and `thameslink-core.toml` in this directory.

## Curation rules

- **Order stations geographically**, end to end, with branches noted in
  comments. The ordering is used to report an incident's affected route:
  the aggregator sorts the incident's matched stations into this order and
  reports the first and last as the route's `from`/`to` ends.
- **Keep `operators` accurate.** When a TOC franchise changes, update both
  the operator code and any historical line definitions. Old codes shouldn't
  silently match new operators.
- **Don't overload `match_keywords`.** Two or three high-precision phrases
  beats ten that produce false positives. Test each addition against recent
  incidents before merging.
- **One line per file.** Makes review and PR diffs sane.

## Generated pass-through stations (`generated/pass-through.toml`)

A line's `[[stations]]` are the stops worth showing, so they skip stations
its trains run through without the catalogue listing them: the Brighton
Main Line lists London Bridge and East Croydon, and its trains pass New
Cross Gate, Sydenham and Norwood Junction in between. An incident "between
New Cross Gate and Norwood Junction" would otherwise name no station of the
line. `generated/pass-through.toml` lists, per line and per pair of
consecutive `[[stations]]`, the stations its trains really run through
(calling or passing), from the CIF timetable:

```toml
source_dates = ["2026-10-07", "2026-10-10", "2026-10-11"]

[lines.southern-brighton-main-line]
LBG-ECR = ["NXG", "BCY", "HPA", "FOH", "SYD", "PNW", "ANZ", "NWD"]
```

It is used **only** by the incident matcher (`common::matcher`), so a
named place there counts as on the line for the station tier and the
two-place rule. It is never a stop: never in `stations`, never sampled,
never in a segment, never serialised to the API or shown on a page. It
lives in a subdirectory so the `*.toml` line glob never reads it as a line.

**It is generated, not edited.** `scripts/generate-pass-through.py` takes,
for each leg, the most common path of the line's own trains (the trains
whose route best fits the line) on a representative Wednesday, Saturday
and Sunday, and keeps only stations in the `stations` reference table. Where
those trains record too few of the stations they pass, a fuller record of the
same route comes from any train of the line's operators that runs along it. A
pair of consecutive stations none of the line's trains runs between
directly (a branch boundary in the station order, such as the Brighton Main
Line's Clapham Junction - London Bridge) is listed under `[breaks]`
(`southern-brighton-main-line = ["CLJ-LBG"]`), so the matcher never treats
that stretch as track when it measures how much of a section a line shares.

**Regenerate it** after each timetable change (the December and May
principal changes, once the new timetable is in `schedule_calling_points_full`,
which holds a rolling fortnight) and after changing a line's `[[stations]]`,
then commit the result:

```sh
# Against any database holding the schedule tables:
uv run scripts/generate-pass-through.py --database-url postgres://...
# Against production, read-only (each query runs in a READ ONLY transaction):
HTTPS_PROXY=socks5://127.0.0.1:1055 uv run scripts/generate-pass-through.py \
  --psql "kubectl --context <context> -n distant-signal exec -i \
  distant-signal-postgres-0 -- psql -U distant_signal -d distant_signal"
```

By default it uses the latest Wednesday, Saturday and Sunday the table
holds; `--date YYYY-MM-DD` (repeatable) picks others. It prints every leg
that lost stations or became a break: check each one. If engineering work
took the line's trains off a leg on those dates, run it again with
`--keep LINE:FROM-TO` (repeatable) to leave that leg as the file has it, and
name the kept legs in the pull request. CI
(`line-catalogue-validator`) fails if the file is missing or does not
parse, or names a line or CRS code the catalogue and
`reference-data/crs-tiploc.csv` do not know, and warns about legs left
stale by a catalogue edit (which the loader ignores until the next
regeneration). CI never queries a database.

## Lines that have not opened (`opens`)

A line can be added before its route opens (a reopened branch, a new
service) with an `opens` date. It must be gated: an ungated line with no
trains does real harm.

- **It reads "Good service".** The aggregator reports every catalogue
  line, and with no incident and no sampled departures it infers good
  service, which it writes to `line_status`. The frontend shows "No data"
  only for a line with no `line_status` row at all.
- **It changes other lines' matching.** A line that reuses a live line's
  exclusive segment turns it into a shared trunk, so the live line's
  incidents also match the ghost line and the live line loses its
  exclusivity. Incidents naming its stations or keywords, or an
  operator-wide incident (a strike notice), match it too.
- **It gets trains.** schedule-reference publishes a population for any
  line with one resolvable station and train membership fills it with the
  live trains that touch it, diversions included (they count passing
  TIPLOCs). It is listed in the lines API, station pages count it as
  serving its stations, and LDBWS sampling at a shared station counts
  other lines' departures for it.

**What the gate does.** `ds-lines`' loaders, `embedded()` and
`parse_lines()` (and `common::config::parse_lines` for a directory), leave
out every line whose `opens` is after London's calendar date when they are
called (`LineDefinition::is_open`, `common::config::open_on`). So the
matcher and segment registry, the aggregator (which also prunes the line's
`line_status` row: there is none), poller-incidents, poller-ldbws, the
api's lists, coverage and matcher, schedule-reference, full-coverage and
trust-backlog all never see the line, with no change of their own. Each
line left out is logged at info, though a service whose `--lines-dir`
parser runs before its logging is set up drops that line. The line is hidden,
not labelled: nothing shows "opens on" (the date never reaches the api). A
line with no `opens` is unaffected, on every date. `embedded_unfiltered()`
and `parse_lines_unfiltered()` return every line, for tooling;
`line-catalogue-validator` reads every file itself.

**When it appears.** The gate is evaluated when a catalogue is loaded, and
every service loads its catalogue once, at startup, and builds its indices
from it there (the api's matcher and CRS index, the incident poller's
matcher, the backlog consumer's station scope). A running service never
picks up an opening: the line appears in each service at its first start
on or after `opens`. So:

- Set `opens` to the day of the first public service, never earlier. Once
  the date passes, a started service shows the line, as "Good service" if
  no trains run yet.
- The release carrying the line must be deployed before that day. On the
  day, restart the services that load the catalogue (api, schedule-reference,
  aggregator, ingest-writer, full-coverage-consumer, trust-backlog-consumer,
  poller-incidents, poller-ldbws), or deploy. Until a service restarts it
  keeps hiding the line: late, never early. Services restart at different
  times, so for a while some show the line and some do not (an incident
  may be matched to it before the aggregator reports it); a restart of the
  rest settles it.
- `common::config::next_opening` gives the next `opens` still to come in
  an unfiltered catalogue: the day a service started today needs its next
  restart. No service acts on it yet.

**Release order.** The catalogue is embedded in each binary, so a line
file reaches a service only inside a `ds-lines` build that has the gate:
an older build has neither the line nor the gate, and no floor or contract
header is needed. The one exception is `--lines-dir`/`LINES_DIR` pointed
at a newer catalogue than the build (the chart never sets it): an older
build ignores `opens` (`LineDefinition` does not deny unknown fields) and
would serve the line at once. Never point a build older than the gate at
a catalogue that uses `opens`.

**Checked by the validator** (which reads every line, open or not):

- `opens` is a quoted `"YYYY-MM-DD"` date; anything else fails to load.
- Error: `opens` more than 36 months away (a typo, or a route too far off
  to define).
- Error: `opens` anywhere but the top of the file, such as in a
  `[[stations]]` entry. A station has no opening date: the loader ignores
  one, so the station would be served at once.
- Warning: `opens` on or before today. The line has opened and the field
  gates nothing; delete it.
- Every other check applies unchanged. In particular every CRS must be in
  `reference-data/crs-tiploc.csv`: the gate opens the line on its date
  with no further review, so it must be complete when it merges. A new
  station with no CRS in CORPUS yet cannot be defined until a CORPUS
  refresh brings it. Segment sharing counts the line too, so the baseline
  records the sharing it will create on opening: review it then.

A test in `crates/ds-lines` (`GATED`) lists the lines that set `opens`:
adding one names it there, and the pull request that deletes the field
removes it.

**New stations on a live line** have no gate: add them in the release that
ships around the day they open. Early is mild (the line lists a stop with
no calls), but a station that replaces another, or changes a line's
segments, should land with the timetable change.

**After opening**, delete the field (the validator warns) and the `GATED`
entry, and regenerate `generated/pass-through.toml`: legs generated before
opening came from whatever trains touched the line, diversions included.

### Example (illustrative, not a line in `lines/`)

```toml
id = "gwr-portishead-line"
name = "Portishead Line"
mode = "national-rail"
category = "commuter"
operators = ["GW"]
# Illustrative date: set the announced first public service day.
opens = "2028-12-10"

sample_stations = ["PSN"]
destination_crs_filter = ["POH"]
match_keywords = ["Portishead Line"]

[[stations]]
crs = "BRI"
role = "terminus"
segment = "xc-bristol"

[[stations]]
crs = "BMT"
role = "minor"
segment = "xc-south-west"

[[stations]]
crs = "PSN"
role = "junction"   # Parson Street Junction: the junction is on the trunk
segment = "xc-south-west"

[[stations]]
crs = "PIA"
role = "minor"
segment = "gwr-portishead-line"

[[stations]]
crs = "POH"
role = "terminus"
segment = "gwr-portishead-line"
```

Before 10 December 2028 no service has this line; `xc-south-west` stays
whatever the open lines make it. From that date each service shows it at
its next start.

## Adding a complex operator

For a TOC like SWR with multiple routes:

1. Create one line file per passenger route (`swr-south-west-main.toml`,
   `swr-portsmouth-direct.toml`, etc.).
2. Use the same segment name (e.g. `swr-trunk-waterloo`) on all the lines
   that share trunk track. Junction stations belong to the shared trunk;
   exclusive segments start at the next station.
3. Set `destination_crs_filter` (and/or `headcode_prefixes`) so LDBWS
   inference at shared stations counts only the line's own services.
4. Add `match_keywords` for any colloquial line names ("Portsmouth Direct",
   "Alton line").
5. Run the test suite. Add a scenario that exercises the new line's shared
   trunks and exclusive segments — both shapes of incident must produce
   the right behaviour.

## Design notes

- **Per-line thresholds matter.** A 5-minute delay on a 15-min-frequency
  commuter route is more disruptive than the same delay on an hourly
  long-distance route.
- **Knowledgebase prose is the gold.** When an active KB incident exists,
  prefer its description text as the `reason` over anything we infer.
- **Inference is a fallback, not a primary signal.** Only emit non-Good
  inferred statuses with reasonable sample sizes (`min_sample_size`).
- **Make data quality visible.** Clients should be able to tell whether a
  status came from a curated source or was inferred. We expose this via
  `dataQuality` on every status.
- **Junction stations belong to the shared trunk.** This is the single
  most important rule when authoring line definitions. The exclusive
  segment starts *after* the junction.
