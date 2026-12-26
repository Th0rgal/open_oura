# Popsicle (ovulation and fertile-window model)

Popsicle is an on-device PyTorch model in the Oura app (versions 1.6.0 and 1.9.1). For
one menstrual cycle, it estimates ovulation and the next period, and says whether
ovulation is confirmed.

**This is not birth control.** Do not use it to avoid or plan a pregnancy. Oura's
Fertile Window is a regulated product; this page and runner are not.

The model is not in this repo. Run your own copy:

```sh
python tools/run_popsicle.py MODEL.pt [--input cycle.json] [--json]
```

## Inputs

Everything is float32. Cycle day 1 is the first day of the period.

| Input | Shape | Accepted |
| --- | --- | --- |
| Highest temperature, per night | T, 1 to 67 nights | 35.5 to 37.5 °C |
| Average breathing rate, per night | T | 8 to 24 per minute |
| Average heart rate, per night | T | 30 to 120 bpm |
| Age | 1 | 1 to 140 years |
| Typical cycle length | 1 | 12 to 90 days, default 28 |
| Typical luteal length | 1 | 8 to 19 days, default 13 |
| Hormones, complete cycle | 1 each | 0 or 1 |
| Past cycle lengths | any | 12 to 90, others ignored |
| Past follicular lengths | any | 10 to 30, others ignored |
| Positive LH test days | any | cycle days |
| Exclusion tags (1.9.1 only) | 0, or N×3 | type, cycle day, duration |

- Missing nights are NaN. Missing and out-of-range values reach the networks as 0.
- NaN or -1 selects a default. Age has none.
- A wrong type or shape, or a flag outside 0 to 1, raises an error. Other single values
  out of range return an exclusion code.
- Only tags of type 0 (emergency contraception) are kept. They always last 5 days, and
  those nights count as missing.

## Method

Three small recurrent networks read the nights. One scores each day from 0 to 1 for
signs of past ovulation. The others estimate the ovulation and period days. A simpler
network estimates the shortest follicular phase from past cycles.

Rules then replay the cycle, using only data up to each day. The first match wins:

1. Invalid typical cycle length, luteal length or age, or hormones: **calendar**.
   The period is the typical cycle length. No ovulation day is given.
2. A positive LH test on or before that day: **LH**. Ovulation is the test day plus 1.
3. Otherwise: **physiology**, the networks' days.

A forecast is valid if the cycle is at least 19 days, the ovulation day is 10 to 30, and
the luteal phase is 7 to 17 days (7 to 19 in 1.9.1).

## Confirming ovulation

| Level | Day score, 2 days in a row | Days since ovulation |
| --- | --- | --- |
| Medium | above 0.80 | more than 2 |
| High | above 0.97 | more than 3 |

- Days are counted to the last night with a temperature. A night without one cannot
  start a confirmation.
- A level is easier to keep: the wait is one day shorter, and the cutoff falls by up
  to 0.05 over 7 days. Scores falling less than 0.03 a day also keep it.
- Confirmation can be withdrawn.
- With LH, both the LH day and the networks' day must pass. The lower level counts.

## Outputs

- **Ovulation day**, **period day**. NaN means none.
- **Method**: 0 physiology, 1 calendar, 2 LH.
- **Confirmed**: 0 no, 1 medium, 2 high, NaN not attempted.
- **Future cycles**: typical cycle length, and that minus typical luteal length (NaN if
  not valid).
- **Shortest follicular phase**: 3 to 10 days; 0 with hormones.
- **Day scores**: one per night.
- **Why not confirmed**: four bitmasks (physiology medium, physiology high, LH medium,
  LH high). 1 not attempted, 2 no temperature at all, 4 ovulation too recent, 8 scores
  not strong, 16 passed but no temperature today, 32 period in the past (1.6.0 only).
- **Exclusion**:

| Code | Meaning |
| --- | --- |
| 0 | none |
| 1 | hormones |
| 2 | insufficient temperature data; medium at most, and only with LH |
| 4 | invalid lengths |
| 5 | past the predicted period, and a period today would make the cycle invalid |
| 6, 7, 8 | invalid age, typical cycle length, typical luteal length |
| 9 | data went missing after a confirmation; the last usable forecast is kept |

Code 3 is never produced. 1.9.1 adds:

- **Risk**, one per cycle day: high or low, set by rules from the shortest follicular
  phase, the ovulation day and how firmly it is confirmed. The runner leaves it out, so
  that it is not mistaken for birth control advice.
- **Confirmation days**: ovulation day and day reached, for medium, then high. Kept
  after a withdrawal.
- **Exclusion tags**: type, first day, duration. 0 emergency contraception;
  temperature 1 missing, 2 rejected; breathing 3, 4; heart rate 5, 6.

## 1.6.0 and 1.9.1

| | 1.6.0 | 1.9.1 |
| --- | --- | --- |
| Insufficient data | more than 3 nights missing in a row | more than 33% of nights so far |
| Out-of-range temperature | not counted as missing | counted |
| Then, without LH | calendar | networks' days, unconfirmed |
| Several LH tests | last in the list | earliest |
| Period with LH | ovulation + typical luteal length | period network |
| Invalid forecast | calendar | last usable forecast, medium at most |
| Code 5 | high drops to medium | level kept; also given when days past the period exceed the shortest follicular phase; not for a complete cycle |
| Complete cycle | last night left out | all nights used; real length checked |

In 1.6.0, data lost soon after a confirmation can also give code 5: the cycle is still
too short to be valid. The recurrent networks differ; the follicular one is identical.

## Chance of conception (app, not model)

Looked up from the ovulation day (day 0). Peak: -3 to -1. High: -5, -4, 0, +1.
Medium: -7, -6, +2. Low: other days. Unknown without an ovulation day.

## Evidence

All inputs were made up.

- **Run, whole model, both versions:** types, shapes, 67 and 68 nights, limits,
  defaults, LH cases, data gaps, tags, risk.
- **Run, rules only, with scripted scores:** cutoffs, delays, missing-data boundary.
- **Compared:** an independent rewrite of the rules agreed on every day of 3,000 random
  cycles per version, leaving out day scores, future cycles and output tags.
- **Read only:** the 10-day ceiling on the shortest follicular phase, and the chance
  of conception (app 7.36.0).

## Unknown

- Accuracy, and whether a local run matches the app's stored results.
- How the app prepares nightly values, handles cycles past 67 nights, and shows risk or
  withdrawn confirmations.
- The training data, and any link to Oura's published methods.
