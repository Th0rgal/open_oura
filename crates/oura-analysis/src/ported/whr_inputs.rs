//! Inputs of the workout heart rate network `whr_2_7_1` from the ring's `0x73` (`ehr_trace`) and
//! `0x74` (`ehr_acm_intensity`) events, assembled as the reference implementation does.
//!
//! * Each `0x73` event holds up to four `(freq1, freq2, pov_x10)` triples of one trace type
//!   (1 PPG, 0 ACM). Triples with `freq1 == 0` are dropped. Events with the same time are one
//!   group. Two groups at most 1 s apart whose triples fit in five slots are one 12 s window.
//! * A window becomes five rows `[start, end, freq1, freq2, pov_x10, 0]` with
//!   `start = k * 12 + 2` and `end = k * 12 + 12`. A missing slot is `inf` in the last four
//!   columns. One empty window precedes a group that starts two or more windows after the
//!   previous one, and empty windows are appended until the session length is covered.
//! * `0x74` values are flattened to floats on a 2 s timeline (2, 4, 6, ...).

use serde_json::Value;

const TAG_EHR_TRACE: u8 = 0x73;
const TAG_EHR_INTENSITY: u8 = 0x74;
const WINDOW_S: f64 = 12.0;
const SLOTS: usize = 5;
const MERGE_GAP_S: f64 = 1.0;

type Triple = (i64, i64, i64);

#[derive(Debug, Default, Clone, PartialEq)]
pub struct WhrInputs {
    /// `[n_ppg, 5, 6]` row-major.
    pub ppg: Vec<f32>,
    /// `[n_acm, 5, 6]` row-major.
    pub acm: Vec<f32>,
    pub intensities: Vec<f32>,
}

impl WhrInputs {
    pub fn ppg_windows(&self) -> usize {
        self.ppg.len() / (SLOTS * 6)
    }
    pub fn acm_windows(&self) -> usize {
        self.acm.len() / (SLOTS * 6)
    }
}

/// Windows of up to five traces for the events `(time, triples)` of one trace type.
fn trace_windows(events: &[(f64, Vec<Triple>)], start: f64, end: f64) -> Vec<Vec<Triple>> {
    let mut groups: Vec<(f64, Vec<Triple>)> = Vec::new();
    for (t, triples) in events {
        let kept = triples.iter().copied().filter(|x| x.0 != 0);
        match groups.last_mut() {
            Some(last) if last.0 == *t => last.1.extend(kept),
            _ => groups.push((*t, kept.collect())),
        }
    }
    let mut windows: Vec<Vec<Triple>> = Vec::new();
    let (mut prev, mut i) = (start, 0);
    while i < groups.len() {
        let (t, mut tr) = (groups[i].0, groups[i].1.clone());
        if ((t - prev) / WINDOW_S - 1.0).trunc() as i64 > 0 {
            windows.push(Vec::new());
        }
        let mut merged = false;
        if i + 1 < groups.len() {
            let (t2, tr2) = &groups[i + 1];
            if t2 - t <= MERGE_GAP_S && tr2.len() <= SLOTS.saturating_sub(tr.len()) {
                let mut both = tr2.clone();
                both.extend(tr);
                tr = both;
                merged = true;
            }
        }
        windows.push(tr);
        i += if merged { 2 } else { 1 };
        prev = t;
    }
    let length = end - start;
    let mut extra = 0usize;
    while ((windows.len() + extra) as f64) * WINDOW_S + WINDOW_S < length {
        extra += 1;
    }
    windows.extend(std::iter::repeat_with(Vec::new).take(extra));
    windows
}

fn tensor(windows: &[Vec<Triple>]) -> Vec<f32> {
    let mut out = vec![f32::INFINITY; windows.len() * SLOTS * 6];
    for (k, w) in windows.iter().enumerate() {
        let (s, e) = ((k as f64 * WINDOW_S + 2.0) as f32, (k as f64 * WINDOW_S + WINDOW_S) as f32);
        for slot in 0..SLOTS {
            let row = &mut out[(k * SLOTS + slot) * 6..(k * SLOTS + slot + 1) * 6];
            row[0] = s;
            row[1] = e;
            if let Some(&(f1, f2, p)) = w.get(slot) {
                row[2..].copy_from_slice(&[f1 as f32, f2 as f32, p as f32, 0.0]);
            }
        }
    }
    out
}

/// Inputs for the session `[start, end]` (unix seconds) from decoded events
/// `(ring ds, tag, json, captured_unix)`, placed with the caller's clock.
pub fn whr_inputs(
    events: &[(i64, u8, String, i64)],
    unix_s: &dyn Fn(i64, i64) -> Option<f64>,
    start: f64,
    end: f64,
) -> WhrInputs {
    let mut acm: Vec<(f64, Vec<Triple>)> = Vec::new();
    let mut ppg: Vec<(f64, Vec<Triple>)> = Vec::new();
    let mut intensities = Vec::new();
    for (ds, tag, json, cu) in events {
        if *tag != TAG_EHR_TRACE && *tag != TAG_EHR_INTENSITY {
            continue;
        }
        let Some(t) = unix_s(*ds, *cu) else { continue };
        if t < start || t > end {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(json) else { continue };
        if *tag == TAG_EHR_TRACE {
            let peaks = v["peaks"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
            let triples = peaks
                .iter()
                .map(|p| (p["freq1"].as_i64().unwrap_or(0), p["freq2"].as_i64().unwrap_or(0), p["pov_x10"].as_i64().unwrap_or(0)))
                .collect();
            match v["trace_type"].as_i64() {
                Some(1) => ppg.push((t, triples)),
                Some(0) => acm.push((t, triples)),
                _ => {}
            }
        } else if let Some(a) = v["intensity"].as_array() {
            intensities.extend(a.iter().filter_map(Value::as_f64).map(|x| x as f32));
        }
    }
    WhrInputs {
        ppg: tensor(&trace_windows(&ppg, start, end)),
        acm: tensor(&trace_windows(&acm, start, end)),
        intensities,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The same synthetic cases as tools/test_whr_model.py.
    #[test]
    fn four_plus_one_events_merge_into_one_window() {
        let ev = vec![
            (100.0, vec![(60, 61, 30), (0, 0, 0), (90, 90, 20), (120, 118, 10)]),
            (100.1, vec![(70, 70, 5)]),
            (112.0, vec![(62, 62, 40)]),
            (112.2, vec![(75, 75, 6)]),
        ];
        let w = trace_windows(&ev, 90.0, 130.0);
        assert_eq!(w.len(), 3);
        assert_eq!(w[0], vec![(70, 70, 5), (60, 61, 30), (90, 90, 20), (120, 118, 10)]);
        assert_eq!(w[1], vec![(75, 75, 6), (62, 62, 40)]);
        assert!(w[2].is_empty());
    }

    #[test]
    fn a_gap_adds_a_single_empty_window() {
        let w = trace_windows(&[(100.0, vec![(60, 60, 9)]), (160.0, vec![(61, 61, 9)])], 100.0, 170.0);
        assert_eq!(w.iter().take(3).map(Vec::len).collect::<Vec<_>>(), vec![1, 0, 1]);
    }

    #[test]
    fn tensor_layout() {
        let t = tensor(&[vec![(70, 71, 33)]]);
        assert_eq!(&t[0..6], &[2.0, 12.0, 70.0, 71.0, 33.0, 0.0]);
        assert_eq!(&t[6..8], &[2.0, 12.0]);
        assert!(t[8].is_infinite());
    }

    #[test]
    fn inputs_split_by_type_and_window() {
        let ev = |ds: i64, tag: u8, j: &str| (ds, tag, j.to_string(), 0);
        let events = vec![
            ev(1000, TAG_EHR_TRACE, r#"{"trace_type":1,"peaks":[{"freq1":80,"freq2":80,"pov_x10":9}]}"#),
            ev(1002, TAG_EHR_TRACE, r#"{"trace_type":0,"peaks":[{"freq1":110,"freq2":111,"pov_x10":7}]}"#),
            ev(1010, TAG_EHR_INTENSITY, r#"{"intensity":[1,2,3]}"#),
            ev(90_000, TAG_EHR_INTENSITY, r#"{"intensity":[9]}"#),
        ];
        let i = whr_inputs(&events, &|ds, _| Some(ds as f64 / 10.0), 100.0, 140.0);
        assert_eq!(i.ppg_windows(), 3);
        assert_eq!(i.acm_windows(), 3);
        assert_eq!(i.intensities, vec![1.0, 2.0, 3.0]);
        assert_eq!(&i.ppg[0..6], &[2.0, 12.0, 80.0, 80.0, 9.0, 0.0]);
    }
}
