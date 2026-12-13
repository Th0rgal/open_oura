# Ring clock

`oura_protocol::ring_clock::RingClock` turns a ring timestamp (`ring_timestamp`, a per-boot counter in
deciseconds) and the time the phone captured the event (`captured_unix`) into Unix seconds.
`oura_store::ring_clock::ring_clock(db)` builds it from a database: it reads the same rows in the same
order as `Store::decoded_events` (events plus phone anchors, ordered by capture time and insertion
id), and parses JSON only for the time syncs. `RingClock::from_events` builds it from rows already
read.

## Epochs

The counter restarts near zero when the ring reboots (battery drain, firmware reset). Anchoring every
timestamp to one global maximum would put older boots months off. The clock walks the events in
`(captured_unix, id)` order and starts a new **epoch** at each backward jump of more than 6 h of ring
time. An epoch records its ring-time range, its capture-time range, the ring time and capture time of
its newest event (the fallback anchor), its anchors, and the ring time of each `ring_start` (`0x41`).
`Epoch` is serializable so a caller can cache the epochs it has built and add later events with
`RingClock::add_event`.

An event belongs to the epoch whose range contains its ring time (with 6 h of slack on either side).
When several epochs overlap, the one whose capture-time range is closest to `captured_unix` wins.

## Anchors

An **anchor** is a pair (ring time, Unix time) that ties a boot to real time. Three kinds exist:
the `time_sync` ring event (`0x42`), the RTC beacon (`0x85`), and a phone anchor, which the phone
stores in `phone_anchors` when it drains new ring time and which `events_with_anchors` presents as a
`time_sync` row with `"source":"phone"`. An event is dated from the nearest anchor in its epoch (the
earlier one on a tie): `unix = anchor_unix + (ds - anchor_ds) / 10`. `captured_unix` serves as a hint
for choosing the epoch and as a fallback.

## Stalls and erratic counters

Two anchors of one boot agree when the wall-clock time between them equals the counter time within
max(30 min, 2 % of the counter time).

- **Stalled.** Wall time exceeds counter time: the ring was off and the counter stopped. An event
  between the anchors sits on one side of the stall. A `ring_start` between them (or at most 600 ds
  after the later anchor, because the ring logs the restart's `time_sync` just before its
  `ring_start`) marks the stall exactly. Without one, the download time decides: the later anchor's
  offset applies when it does not place the event more than 6 h after `captured_unix`. Several
  `ring_start` rows inside the stall make the events between the first and last of them undated,
  because the lost time cannot be split between the boots.
- **Erratic.** Counter time exceeds wall time (a fresh ring's first days ran weeks of ds in an hour).
  Nothing between the two anchors has a calendar day.

Rows that arrive late (downloaded after a later boot) start an epoch of their own with anchors far
apart. The clock then dates them from the epoch of another boot whose anchors surround the ring
time, using the closest anchors inside the stalled stretch, so a stall of the later boot is not
carried onto them.

## Sources and undated reasons

`resolve(ds, captured_unix)` returns the Unix time with a `ClockSource`:

| Source | Meaning |
|---|---|
| `Anchor` | Dated by an anchor of its own boot. |
| `Projected` | Dated by another boot's anchor, allowed only when the ring time continues that boot's counter. A replayed old boot downloaded after a newer one would otherwise look like the future. |
| `Fallback` | Download-time arithmetic, for a boot drained sync after sync (capture span at least half the ring-time span). Off by up to one sync gap. |
| `Undated` | Nothing ties the boot to real time. |

`Anchor` and `Projected` are dated.
`UndatedReason` explains an `Undated` result:

- `MissingAnchor`: the epoch has no anchor and was downloaded in one go. A sync can anchor it only
  while it is the newest epoch (`is_in_latest_unanchored_epoch`).
- `AcceleratedCounter`: the erratic case above, or a counter that jumped ahead of its capture time.
- `AmbiguousRebootStall`: several reboots inside one stall.

`dated_unix_s` returns `None` for `Undated`. `history_stats` and `trusted_history_stats` report the
elapsed days, the observed coverage and the number of calendar days of the dated observations, and
`diagnostics` lists the epochs for support exports.

## Time zone at each instant

`ring_clock::zones::Zones` holds the phone's zone, taken from ring-written `time_sync` rows
(`timezone_s`, half-hour steps). A local date or clock time uses the zone in force at that instant, so
the days before a trip keep their own zone. Instants at or after the newest sync use the phone's
zone, which follows a trip or a daylight saving change the ring has not been told about. A zone
change moves to a phone clock change between the same two zones, when one lies between the syncs.
Phone anchors and rows without a zone are ignored.
