//! Generated controls recorded from Oura Android 7.36.0; see docs/algorithms/cycle.md.
use oura_analysis::ported::cycle::{
    day_type, next_period, CycleNight, DayType, DayTypeInput, PeriodInput, PeriodMethod,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Reference {
    day_types: Vec<DayCase>,
    periods: Vec<PeriodCase>,
}

#[derive(Deserialize)]
struct DayCase {
    temperature: i16,
    deviation: Option<i16>,
    heart_rate: Option<i16>,
    baseline: (i16, i16),
    deviations: Vec<Option<i16>>,
    heart_rates: Vec<Option<i16>>,
    day_types: Vec<u8>,
    expected: u8,
}

#[derive(Deserialize)]
struct PeriodCase {
    today: i64,
    last_period: i64,
    previous_prediction: i64,
    previous_method: u8,
    cycle_length: u8,
    times: Vec<i64>,
    heart_rates: Vec<u32>,
    temperatures: Vec<i16>,
    /// days, date, method, fit variance
    expected: (i32, i64, u8, u32),
}

fn day(code: u8) -> DayType {
    match code {
        1 => DayType::Normal,
        2 => DayType::CycleFixed,
        _ => DayType::Unknown,
    }
}

fn method(code: u8) -> PeriodMethod {
    match code {
        0 => PeriodMethod::Calendar,
        1 => PeriodMethod::Temperature,
        2 => PeriodMethod::KeptTemperature,
        _ => PeriodMethod::Unavailable,
    }
}

fn check(json: &str) {
    let reference: Reference = serde_json::from_str(json).unwrap();
    assert!(!reference.day_types.is_empty() && !reference.periods.is_empty());
    let mut wrong = Vec::new();
    for (i, c) in reference.day_types.iter().enumerate() {
        let got = day_type(&DayTypeInput {
            temperature: c.temperature,
            deviation: c.deviation,
            heart_rate: c.heart_rate,
            baseline_mean: c.baseline.0,
            baseline_spread: c.baseline.1,
            deviations: c.deviations.clone().try_into().unwrap(),
            heart_rates: c.heart_rates.clone().try_into().unwrap(),
            day_types: std::array::from_fn(|k| day(c.day_types[k])),
        });
        if got as u8 != c.expected {
            wrong.push(format!("day type {i}: {got:?}, expected {}", c.expected));
        }
    }
    for (i, c) in reference.periods.iter().enumerate() {
        let nights: Vec<CycleNight> = (0..c.times.len())
            .map(|k| CycleNight {
                time: c.times[k],
                heart_rate: c.heart_rates[k],
                temperature: c.temperatures[k],
            })
            .collect();
        let got = next_period(&PeriodInput {
            today: c.today,
            last_period: c.last_period,
            previous_prediction: c.previous_prediction,
            previous_method: method(c.previous_method),
            cycle_length: c.cycle_length,
            nights: &nights,
        });
        let got = (got.days, got.date, got.method as u8, got.fit_variance);
        if got != c.expected {
            wrong.push(format!("period {i}: {got:?}, expected {:?}", c.expected));
        }
    }
    let total = reference.day_types.len() + reference.periods.len();
    assert!(
        wrong.is_empty(),
        "{} of {total} differ:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(25)].join("\n")
    );
}

#[test]
fn matches_recorded_controls() {
    check(include_str!("../fixtures/cycle-android-7.36.0.json"));
}

/// OURA_CYCLE_REFERENCE=/path/to/reference.json cargo test -p oura-analysis --test cycle_reference -- --ignored
#[test]
#[ignore = "needs a locally generated reference"]
fn matches_full_reference() {
    check(&std::fs::read_to_string(std::env::var("OURA_CYCLE_REFERENCE").unwrap()).unwrap());
}
