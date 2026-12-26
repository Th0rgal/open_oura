# Cycle: day type and next period

Two ecore rules from Oura Android 7.36.0 (versionCode 261208040), ported in
`oura-analysis::cycle`. Addresses are ELF offsets in `libappecore.so`; Ghidra shows
them `0x100000` higher. Neither rule estimates fertile days. They are not birth control.

## Day type

`cycle_tracking_calculate @ 0xedfa8`. It keeps normal luteal warmth from lowering
Readiness.

1. Heart rate more than 5 bpm above its 30-night mean: `Unknown`.
2. Fill gaps of up to two nights from the next older night.
3. Take 5-night median temperature deviations, newest first: A, B, C. Any missing:
   `Unknown`.
4. Warm if A − B > 0.15 °C, or if A − B and B − C are both > 0.05 °C. Also warm if the
   results 4 and 5 nights ago were `CycleFixed` and A > B, or if last night's was and
   A < B.
5. `CycleFixed` if warm and tonight's deviation is > 0.05 °C, otherwise `Normal`.
6. Back to `Normal` if the Readiness temperature contributor would still score 1–69
   with 0.20 °C taken off tonight's temperature.

## Next period

`cycle_prediction_calculate @ 0xec5c8`.

1. Fewer than 30 nights, or less than 55 days covered: use the calendar, which is the
   last period plus whole cycle lengths (default 28 days). An overdue date is kept for
   14 days.
2. The expected date is the previous prediction, or the calendar date if there is none.
   Keep it when it is 14 days ago to 6 days ahead and the last period began more than 14
   days ago. When it is 1.5 cycles or more ahead, use the calendar.
3. Drop nights with heart rate 5 bpm or more above the 30-night mean, fill gaps of up to
   two nights, and take a 5-night running median over 60 days. A window with no nights
   counts as 0 °C, so with absolute temperatures a gap of a week can spoil the fit.
4. Fit `offset + amplitude · sin(frequency · day + phase)` (`fit_sin @ 0x11e8b4`). The
   strongest Fourier bin is the starting guess; MINPACK's `lmder1` refines it.
5. Accept 0.18–0.30 rad/day, a cycle of 20.9–34.9 days. Otherwise keep the earlier
   temperature-based date or use the calendar.
6. Evaluate the wave ahead (`sine_from_range @ 0x11e284`), starting today if the expected
   date is at least 5 days but less than a cycle away, otherwise half a cycle from now.
   The period is 5 days after the first peak.

Stamp nights at 00:00 UTC. ecore removes the newest night's time of day before it tests
for a missing last period or previous prediction (0), so with any other time it takes the
0 as a date. The port does the same. It differs on purpose in one way: times too large to be Unix
seconds return `Unavailable`.

The half cycle and the 1.5-cycle limit round to nearest, and the count of whole cycles
rounds down. Decompilers show all three as plain integer casts.

## Evidence

A one-time check when this was ported (December 2026): the library was run in an arm64
emulator on generated inputs and its answers compared with the port. The generator is not
in this repo.

| Rule | Cases | Different |
| --- | --- | --- |
| Day type | 300,000 | 0 |
| Next period | 120,000 | 32 |

All 32 have the same temperature on every night. Their Fourier bins tie, and Oura's
choice comes from single-precision rounding. The other 119,968 next-period cases match
in days, date, method and fit variance. Of the 112,314 with varying temperatures, 31,922
used the fit and none differ. A second run of the same size on new inputs gave 0 and 39
differences, again only where every night has the same temperature.

`crates/oura-analysis/fixtures/cycle-android-7.36.0.json` holds a small separate set recorded
the same way, which the normal tests run. It has generated values only: no personal data
and no Oura code.

```sh
cargo test -p oura-analysis --locked --test cycle_reference
```

This shows agreement with Oura's library, not accuracy on real cycles. On 150 simulated
people, Oura's next-period rule was about 3.0 days off on average and the calendar alone
2.1; that depends on how the cycles were simulated. `sin` and `cos`
came from the host's math library, so a phone could differ in the last bit.
