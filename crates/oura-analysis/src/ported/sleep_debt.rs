//! Sleep debt. Ported from `sleep_debt_calculate @ 0x215658`: a linear-decay
//! weighted sum of nightly shortfall (need − actual), capped and rounded.
//! Index 0 = most recent night. See `docs/algorithms/sleep-debt.md`.

/// Tunable config (defaults from `sleep_debt_get_default_config @ 0x215a2c`).
#[derive(Clone, Copy, Debug)]
pub struct SleepDebtConfig {
    pub min_valid_days: u32,
    pub max_debt_s: i32,
    pub rounding_step_s: i32,
}

impl Default for SleepDebtConfig {
    fn default() -> Self {
        Self {
            min_valid_days: 5,
            max_debt_s: 36_000,   // 10 h
            rounding_step_s: 600, // 10 min
        }
    }
}

#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct SleepDebt {
    pub debt_s: i32,
    pub recent_shortfall_s: i32,
    pub valid: bool,
}

const SENTINEL: i32 = i32::MAX;

/// Sleep debt from per-day actual and needed sleep (seconds), index 0 = most
/// recent. Days with actual/need of 0 or `i32::MAX` are treated as invalid.
pub fn sleep_debt(actual_s: &[i32], need_s: &[i32], cfg: &SleepDebtConfig) -> SleepDebt {
    let n = actual_s.len().min(need_s.len());
    if n == 0 {
        return SleepDebt {
            debt_s: SENTINEL,
            recent_shortfall_s: SENTINEL,
            valid: false,
        };
    }
    let shortfall = |d: usize| -> Option<f64> {
        let (a, need) = (actual_s[d], need_s[d]);
        if a == 0 || a == SENTINEL || need == 0 || need == SENTINEL {
            None
        } else {
            Some(need as f64 - a as f64)
        }
    };
    // newest day weight 1.0, oldest ~0.25 (linear decay 0.75/(n-1))
    let decay = if n == 1 { 0.0 } else { 0.75 / (n as f64 - 1.0) };
    let mut debt = 0.0;
    let mut valid = 0u32;
    for d in 0..n {
        if let Some(sf) = shortfall(d) {
            valid += 1;
            debt += (1.0 - decay * d as f64) * sf;
        }
    }
    let recent = match shortfall(0) {
        Some(v) => v as i32,
        None => {
            return SleepDebt {
                debt_s: 0,
                recent_shortfall_s: SENTINEL,
                valid: false,
            }
        }
    };
    // ecore rounds to whole seconds first, then to the step
    let mut debt = debt.max(0.0).min(cfg.max_debt_s as f64).round() as i32;
    let step = cfg.rounding_step_s;
    if step != 0 {
        debt = (debt + step / 2) / step * step;
    }
    SleepDebt {
        debt_s: debt,
        recent_shortfall_s: recent,
        valid: valid >= cfg.min_valid_days,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn five_nights_one_hour_short() {
        // need 8 h, slept 7 h, 5 nights -> shortfall 3600 each
        let debt = sleep_debt(&[25200; 5], &[28800; 5], &SleepDebtConfig::default());
        // weights 1,0.8125,0.625,0.4375,0.25 sum 3.125 -> 11250 -> round/600 -> 11400
        assert_eq!(debt.debt_s, 11400);
        assert_eq!(debt.recent_shortfall_s, 3600);
        assert!(debt.valid);
    }

    // Made-up nights, expected values from `sleep_debt_calculate` in Android 7.36.0.
    #[test]
    fn matches_ecore_two_step_rounding() {
        let actual = [
            19930, 29640, 32000, 0, 30991, 0, 26508, SENTINEL, 26584, 33723, 28579, 26501, 18372,
            23352,
        ];
        let need = [
            27333, 27592, 27431, 27367, 27610, 27323, 27355, 27475, 27771, 27791, 27485, 27644,
            27447, 27277,
        ];
        let debt = sleep_debt(&actual, &need, &SleepDebtConfig::default());
        // the weighted sum is just under 900 s: 900 -> 1200, not 600
        assert_eq!(debt.debt_s, 1200);
        assert_eq!(debt.recent_shortfall_s, 7403);
        assert!(debt.valid);
    }
}
