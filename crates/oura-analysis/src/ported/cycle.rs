//! Menstrual-cycle rules: the nightly day type and the next-period date. Ported from
//! `cycle_tracking_calculate @ 0xedfa8` and `cycle_prediction_calculate @ 0xec5c8`
//! (Android 7.36.0), with `fit_sin @ 0x11e8b4` and `sine_from_range @ 0x11e284`.
//! Addresses are ELF offsets. The curve fit is in `sine_fit`.
//! See `docs/algorithms/cycle.md`.
//!
//! These are Oura's rules, reproduced for interoperability. They are not birth
//! control and not medical advice.

mod sine_fit;

const DAY: i64 = 86_400;
const HR_WINDOW: usize = 30;
const HR_EXCESS: f32 = 5.0; // bpm above the recent mean

/// Result of [`day_type`]. The discriminants are ecore's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DayType {
    Normal = 1,
    /// Warmth attributed to the luteal phase.
    CycleFixed = 2,
    Unknown = 3,
}

/// Inputs of [`day_type`]. History is newest first and excludes tonight.
/// Temperatures are centi-°C, heart rates are bpm × 8.
#[derive(Clone, Debug)]
pub struct DayTypeInput {
    /// Tonight's nightly temperature.
    pub temperature: i16,
    /// Tonight's deviation from the personal baseline.
    pub deviation: Option<i16>,
    /// Tonight's average heart rate.
    pub heart_rate: Option<i16>,
    /// Temperature baseline mean, × 8.
    pub baseline_mean: i16,
    /// Temperature baseline deviation, × 8.
    pub baseline_spread: i16,
    pub deviations: [Option<i16>; 15],
    /// ecore takes 30 nights but only reads 29: tonight fills the window.
    pub heart_rates: [Option<i16>; 29],
    /// The previous five results.
    pub day_types: [DayType; 5],
}

fn mean(values: impl Iterator<Item = Option<f32>>) -> Option<f32> {
    let (mut sum, mut n) = (0.0f32, 0u32);
    for v in values.flatten() {
        sum += v;
        n += 1;
    }
    (n > 0).then(|| sum / n as f32)
}

fn median5(values: &[Option<f32>]) -> Option<f32> {
    let mut v: Vec<f32> = values.iter().take(5).flatten().copied().collect();
    v.sort_by(f32::total_cmp);
    match v.len() {
        0 => None,
        n if n % 2 == 1 => Some(v[n / 2]),
        n => Some((v[n / 2 - 1] + v[n / 2]) * 0.5),
    }
}

/// Readiness temperature contributor, `recovery_recalculate_temperature_contributor
/// @ 0x118e98`. 0 when the inputs are unusable.
fn temperature_contributor(centi: u16, mean_x8: i16, spread_x8: i16) -> i32 {
    let spread = (spread_x8 as f32 / 8.0) / 100.0;
    let temperature = centi as f32 / 100.0;
    if centi == 0 || spread == 0.0 || temperature >= 43.0 {
        return 0;
    }
    let z = (temperature + (mean_x8 as f32 * -0.125) / 100.0) / spread;
    let score = if z as f64 > 0.15 {
        z.mul_add(-25.0, 105.0)
    } else if z < -0.5 {
        z.mul_add(10.0, 105.0)
    } else {
        100.0
    };
    score.round().clamp(1.0, 100.0) as i32
}

/// Classify tonight. A warm phase is a rise of the median deviation over the two medians
/// before it. It is not reported when tonight is too warm for the luteal phase to explain.
pub fn day_type(input: &DayTypeInput) -> DayType {
    let bpm = |v: Option<i16>| v.map(|x| x as f32 / 8.0);
    let hr_mean = mean(
        std::iter::once(bpm(input.heart_rate)).chain(input.heart_rates.iter().map(|v| bpm(*v))),
    );
    if let (Some(hr), Some(m)) = (bpm(input.heart_rate), hr_mean) {
        if hr - m > HR_EXCESS {
            return DayType::Unknown;
        }
    }

    // Short gaps take the next older value.
    let mut history = input.deviations.map(|v| v.map(|x| x as f32 / 100.0));
    let long_gap = history[0].is_none() && history[1].is_none();
    let mut filled = 0;
    for i in (0..14).rev() {
        if history[i].is_some() {
            filled = 0;
        } else if filled < 2 && history[i + 1].is_some() {
            history[i] = history[i + 1];
            filled += 1;
        }
    }
    let tonight = match input.deviation {
        Some(v) => Some(v as f32 / 100.0),
        None if long_gap => None,
        None => history[0],
    };

    let mut nights = [None; 15];
    nights[0] = tonight;
    nights[1..].copy_from_slice(&history[..14]);
    let (Some(a), Some(b), Some(c)) = (
        median5(&nights),
        median5(&nights[5..]),
        median5(&nights[10..]),
    ) else {
        return DayType::Unknown;
    };

    let fixed = |i: usize| input.day_types[i] == DayType::CycleFixed;
    let warm = a - b > 0.15
        || (a - b > 0.05 && b - c > 0.05)
        || (fixed(4) && fixed(3) && a > b)
        || (fixed(0) && a < b);
    if !warm || !tonight.is_some_and(|t| t > 0.05) {
        return DayType::Normal;
    }
    // Too warm if the contributor stays low even with typical luteal warmth taken off.
    let lowered = (input.temperature as u16).wrapping_sub(20);
    match temperature_contributor(lowered, input.baseline_mean, input.baseline_spread) {
        1..=69 => DayType::Normal,
        _ => DayType::CycleFixed,
    }
}

/// How [`next_period`] reached its date. The discriminants are ecore's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeriodMethod {
    /// Last period plus the usual cycle length, or a kept calendar date.
    Calendar = 0,
    /// Sine fit, or a kept date that came from one.
    Temperature = 1,
    /// The fit was rejected and the earlier temperature-based date kept.
    KeptTemperature = 2,
    /// No last period to count from, or a time that is not in Unix seconds.
    Unavailable = 3,
}

/// One night of [`PeriodInput`]. Leave out nights without a temperature.
#[derive(Clone, Copy, Debug)]
pub struct CycleNight {
    /// Unix seconds.
    pub time: i64,
    /// Average heart rate, bpm × 8. There is no missing value: 0 counts as a reading.
    pub heart_rate: u32,
    /// centi-°C; a deviation or an absolute temperature.
    pub temperature: i16,
}

/// Inputs of [`next_period`]. Times are Unix seconds; ecore expects each at the
/// same time of day. Use 00:00 UTC: ecore removes the newest night's time of day before
/// it tests for 0, so with any other time a 0 below is taken as a date.
#[derive(Clone, Debug)]
pub struct PeriodInput<'a> {
    pub today: i64,
    /// First day of the last period, 0 if unknown.
    pub last_period: i64,
    /// Date returned by the previous call, 0 if none.
    pub previous_prediction: i64,
    pub previous_method: PeriodMethod,
    /// Usual cycle length in days, 0 for ecore's default.
    pub cycle_length: u8,
    /// Newest first, one per day; the order is not checked. ecore ignores the oldest of a
    /// long history.
    pub nights: &'a [CycleNight],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PeriodPrediction {
    /// Days from today, negative when overdue. Also 0 when unavailable, so check `method`.
    pub days: i32,
    /// Unix seconds, 0 when unavailable.
    pub date: i64,
    pub method: PeriodMethod,
    /// Variance of the fitted phase × 100; 0 unless a fit produced the date.
    pub fit_variance: u32,
}

const MIN_NIGHTS: usize = 30;
const MIN_SPAN: u8 = 55; // days
const GRID: usize = 65; // days of temperature kept
const FIT_DAYS: usize = 60;
const FREQUENCY: std::ops::RangeInclusive<f32> = 0.18..=0.3; // radians per day
const PEAK_TO_PERIOD: i32 = 5; // days
const MAX_TIME: u64 = 1 << 40; // seconds; milliseconds and nanoseconds land above it

/// The first multiple of the cycle length after today, counted from the last period.
/// `rest` is the last period's time of day, which the overdue test includes.
fn calendar_date(today: i64, last: i64, rest: i64, length: i32) -> i64 {
    let cycles = (((today - last) / DAY) as f32 / length as f32).floor() as i32;
    let next = last + (length + length * cycles) as i64 * DAY;
    // A recently missed date is kept.
    let overdue = ((next + rest - today) / DAY) as i32 - length > -15;
    if today - last >= 15 * DAY && overdue {
        last + (length * cycles) as i64 * DAY
    } else {
        next
    }
}

/// Days × values, newest first. Returns the number of days covered (wrapping at 256).
fn day_grid(
    nights: &[CycleNight],
    lead: i64,
    temps: &mut [Option<f32>; GRID],
    hrs: &mut [Option<f32>; 90],
) -> u8 {
    let mut day = (lead / DAY).clamp(0, 90) as u32;
    if day >= 90 {
        return 90;
    }
    for (i, night) in nights.iter().enumerate() {
        let at = (day & 0xff) as usize;
        if at < GRID {
            temps[at] = Some(night.temperature as f32 / 100.0);
        }
        hrs[at] = Some((night.heart_rate as f64 / 8.0) as f32);
        if let Some(older) = nights.get(i + 1) {
            let gap = night.time - older.time;
            if gap > DAY {
                day = day.wrapping_add((((gap - 2 * DAY).max(0) + DAY - 1) / DAY + 1) as u32);
            }
        }
        day = day.wrapping_add(1);
        if day & 0xff > 89 {
            break;
        }
    }
    day as u8
}

/// Oldest-first smoothed temperatures for the fit.
fn smoothed(temps: &mut [Option<f32>; GRID], hrs: &[Option<f32>; 90]) -> [f32; FIT_DAYS] {
    let mut hr_mean = None;
    for d in 0..GRID {
        // Later windows would leave the grid, so the last mean is reused.
        if d < FIT_DAYS {
            hr_mean = mean(hrs[d..d + HR_WINDOW].iter().copied());
        }
        if let (Some(hr), Some(m)) = (hrs[d], hr_mean) {
            if hr - m >= HR_EXCESS {
                temps[d] = None;
            }
        }
    }
    for d in 0..GRID - 2 {
        temps[d] = temps[d].or(temps[d + 1]).or(temps[d + 2]);
    }
    let mut out = [0.0; FIT_DAYS];
    for (d, v) in out.iter_mut().rev().enumerate() {
        *v = median5(&temps[d..]).unwrap_or(0.0);
    }
    out
}

/// Days from today to the first peak of the fitted wave at or after `offset`.
fn next_peak(fit: &sine_fit::Sine, offset: i32, count: usize) -> i32 {
    let wave: Vec<f32> = (0..count)
        .map(|i| fit.at((offset + (FIT_DAYS + i) as i32) as f32))
        .collect();
    let peak = wave.windows(3).position(|w| w[0] < w[1] && w[2] < w[1]);
    let index = match peak {
        Some(i) => i + 1,
        None if wave[0] <= wave[count - 1] => count - 1,
        None => 0,
    };
    offset + index as i32
}

/// Predict the next period from recent temperatures, or from the calendar
/// when there is too little data or no believable wave.
pub fn next_period(input: &PeriodInput) -> PeriodPrediction {
    let length = if input.cycle_length == 0 {
        28
    } else {
        input.cycle_length as i32
    };
    let nights = &input.nights[..input.nights.len().min(89)];
    let unavailable = PeriodPrediction {
        days: 0,
        date: 0,
        method: PeriodMethod::Unavailable,
        fit_variance: 0,
    };
    // Not in ecore: keeps the date arithmetic below from overflowing.
    let plausible = |t: i64| t.unsigned_abs() < MAX_TIME;
    if ![input.today, input.last_period, input.previous_prediction]
        .into_iter()
        .chain(nights.iter().map(|n| n.time))
        .all(plausible)
    {
        return unavailable;
    }

    // Work at the newest night's time of day.
    let origin = nights.first().map(|n| n.time);
    let since_origin = |t: i64| origin.map_or(0, |o| (t - o).rem_euclid(DAY));
    let today = origin.map_or(input.today, |o| input.today - (input.today - o) % DAY);
    let last_rest = since_origin(input.last_period);
    let last = input.last_period - last_rest;
    let days_to = |t: i64| ((t - today) / DAY) as i32;

    let calendar = || {
        if last <= 0 {
            return unavailable;
        }
        let date = calendar_date(today, last, last_rest, length) + last_rest;
        let days = (date as i32).wrapping_sub(today as i32) / DAY as i32;
        PeriodPrediction {
            days,
            date,
            method: PeriodMethod::Calendar,
            fit_variance: 0,
        }
    };
    if nights.len() < MIN_NIGHTS {
        return calendar();
    }

    let mut temps = [None; GRID];
    let mut hrs = [None; 90];
    if day_grid(nights, today - nights[0].time, &mut temps, &mut hrs) < MIN_SPAN {
        return calendar();
    }
    let curve = smoothed(&mut temps, &hrs);

    let previous_rest = since_origin(input.previous_prediction);
    let mut previous = input.previous_prediction - previous_rest;
    let from_temperature = matches!(
        input.previous_method,
        PeriodMethod::Temperature | PeriodMethod::KeptTemperature
    );
    let last_days = days_to(last) as i16;
    let mut due = 0i32;
    if last != 0 {
        if previous == 0 {
            previous = calendar_date(today, last, 0, length);
        }
        let days = days_to(previous) as i16 as i32;
        if (-14..=6).contains(&days) && last_days < -14 {
            let method = if from_temperature {
                PeriodMethod::Temperature
            } else {
                PeriodMethod::Calendar
            };
            return PeriodPrediction {
                days,
                date: previous + previous_rest,
                method,
                fit_variance: 0,
            };
        }
        if days >= (length as f32 * 1.5).round() as i32 {
            return calendar();
        }
        due = days;
    }

    let fit = sine_fit::fit(&curve);
    if fit.frequency < *FREQUENCY.start() || fit.frequency > *FREQUENCY.end() {
        let days = days_to(previous);
        if !from_temperature || days < -5 || last_days > -7 {
            return calendar();
        }
        let date = previous + previous_rest;
        return PeriodPrediction {
            days,
            date,
            method: PeriodMethod::KeptTemperature,
            fit_variance: 0,
        };
    }

    // Start today if the expected date is 5 days to a cycle away, else half a cycle ahead.
    let (offset, count) = if due < 5 || length <= due {
        ((length as f32 / 2.0).round() as i32, length + 4)
    } else {
        (0, length - 4)
    };
    let days = next_peak(&fit, offset, count.min(255) as usize) + PEAK_TO_PERIOD;
    PeriodPrediction {
        days,
        date: input.today + days as i64 * DAY,
        method: PeriodMethod::Temperature,
        fit_variance: (fit.phase_variance * 100.0) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TODAY: i64 = 20_000 * DAY;

    fn wave(period: f64, nights: i64) -> Vec<CycleNight> {
        (0..nights)
            .map(|i| CycleNight {
                time: TODAY - i * DAY,
                heart_rate: 440,
                temperature: (25.0 * (std::f64::consts::TAU * -i as f64 / period).sin()).round()
                    as i16,
            })
            .collect()
    }

    fn predict(nights: &[CycleNight]) -> PeriodPrediction {
        next_period(&PeriodInput {
            today: TODAY,
            last_period: TODAY - 10 * DAY,
            previous_prediction: 0,
            previous_method: PeriodMethod::Unavailable,
            cycle_length: 28,
            nights,
        })
    }

    #[test]
    fn wave_needs_55_days_and_a_plausible_period() {
        assert_eq!(predict(&wave(28.0, 90)).method, PeriodMethod::Temperature);
        assert_eq!(predict(&wave(28.0, 54)).method, PeriodMethod::Calendar);
        assert_eq!(predict(&wave(17.0, 90)).method, PeriodMethod::Calendar);
        assert_eq!(predict(&wave(40.0, 90)).method, PeriodMethod::Calendar);
    }

    #[test]
    fn calendar_counts_from_the_last_period() {
        let p = predict(&[]);
        assert_eq!(
            (p.days, p.date, p.method),
            (18, TODAY + 18 * DAY, PeriodMethod::Calendar)
        );
    }

    #[test]
    fn times_not_in_seconds_are_unavailable() {
        let good = PeriodInput {
            today: TODAY,
            last_period: TODAY - 10 * DAY,
            previous_prediction: TODAY + 18 * DAY,
            previous_method: PeriodMethod::Calendar,
            cycle_length: 28,
            nights: &wave(28.0, 90),
        };
        assert_ne!(next_period(&good).method, PeriodMethod::Unavailable);
        for bad in [i64::MIN, i64::MAX, TODAY * 1_000, TODAY * 1_000_000_000] {
            let mut nights = good.nights.to_vec();
            nights[40].time = bad;
            for input in [
                PeriodInput {
                    today: bad,
                    ..good.clone()
                },
                PeriodInput {
                    last_period: bad,
                    ..good.clone()
                },
                PeriodInput {
                    previous_prediction: bad,
                    ..good.clone()
                },
                PeriodInput {
                    nights: &nights,
                    ..good.clone()
                },
            ] {
                assert_eq!(next_period(&input).method, PeriodMethod::Unavailable);
            }
        }
    }

    #[test]
    fn warm_phase_needs_a_rise() {
        let mut input = DayTypeInput {
            temperature: 3630,
            deviation: Some(30),
            heart_rate: Some(440),
            baseline_mean: 28_800,
            baseline_spread: 160,
            deviations: std::array::from_fn(|i| Some(if i < 4 { 30 } else { 0 })),
            heart_rates: [Some(440); 29],
            day_types: [DayType::Normal; 5],
        };
        assert_eq!(day_type(&input), DayType::CycleFixed);
        input.deviations = [Some(30); 15];
        assert_eq!(day_type(&input), DayType::Normal);
        input.heart_rate = Some(500);
        assert_eq!(day_type(&input), DayType::Unknown);
    }
}
