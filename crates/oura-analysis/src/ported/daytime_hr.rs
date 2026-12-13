//! Daytime heart-rate rows: a daytime-HR session (feature session `0x6c`, feature 2, from its start to
//! its end) and the green-LED beats of `0x80` events in between, reduced to up to three heart-rate rows
//! when the session ends. These are the awake heart-rate rows (source Awake). The 5-minute night
//! heart rate of `hrv_event` (`0x5d`) gives its rest rows ([`rest_rows`]).
//!
//! [`session_rows`] is the reduction; [`awake_rows`] finds the sessions in decoded events and dates
//! them with the ring-written time syncs.

use super::activity_day::Anchor;
use serde_json::Value;

/// Beats a session keeps; later beats are dropped.
pub const MAX_BEATS: usize = 800;
/// Daytime-HR feature id of `feature_session`.
pub const DAYTIME_HR_FEATURE: i64 = 2;

/// One beat of an `0x80` event: inter-beat interval in ms, quality field (1 is valid) and motion category
/// (0 is still).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Beat {
    pub ibi_ms: u16,
    pub quality: u8,
    pub category: u8,
}

/// Row quality: Good, Average or Bad (codes 0, 1 and 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    Good = 0,
    Average = 1,
    Bad = 2,
}

/// One heart-rate row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// Whole Unix seconds.
    pub unix_s: i64,
    pub bpm: u32,
    pub quality: Quality,
    /// Measurement duration code: 1 below 66 s, 2 from 66 to 180 s, 0 otherwise (`measurement_duration`
    /// is 60 times the code).
    pub duration_code: u8,
    /// Percent of the session's beats that are valid.
    pub ibi_quality: u32,
}

/// The session's quality and the motion category limit of a Bad session: Good when more than 11 valid
/// beats are still (category 0), Average when more than 6 have category below 2, Bad when more than 6
/// have category up to `maxcat`, the smallest k up to 6 with more than 6 valid beats of category up to k
/// (7 when there is none); `None` gives no output.
fn quality_of(beats: &[Beat]) -> (Option<Quality>, u8) {
    let count = |f: &dyn Fn(u8) -> bool| beats.iter().filter(|b| b.quality == 1 && f(b.category)).count();
    let maxcat = (0..7u8).find(|&k| count(&|c| c <= k) > 6).unwrap_or(7);
    let q = if count(&|c| c == 0) > 11 {
        Some(Quality::Good)
    } else if count(&|c| c < 2) > 6 {
        Some(Quality::Average)
    } else if count(&|c| c <= maxcat) > 6 {
        Some(Quality::Bad)
    } else {
        None
    };
    (q, maxcat)
}

/// The candidate at percentile `p` of `cands` (sorted by bpm, then time): position `(n - 1) p / 100` in
/// float32, bpm interpolated between its floor and ceiling entries and rounded, time from the floor entry
/// for `p` up to 50 and the ceiling entry above.
fn pick(cands: &[Row], p: u32) -> Row {
    let n = cands.len();
    let last = (n - 1) as f32;
    let pos = (last * (p as f32 / 100.0) + 1.0) - 1.0;
    let (i, j) = (pos.floor(), pos.ceil());
    if i < 0.0 {
        return cands[0];
    }
    let (i, j) = (i as usize, j as usize);
    if n <= j {
        return cands[n - 1];
    }
    let frac = pos - i as f32;
    let (bi, bj) = (cands[i].bpm as f32, cands[j].bpm as f32);
    let bpm = ((bj - bi) * frac + bi).round() as u32;
    let base = if p > 50 { cands[j] } else { cands[i] };
    Row { bpm, ..base }
}

/// The rows of one session that started at `t0` and ended at `t_end` (whole Unix seconds) with `beats` in
/// arrival order. Beat k is dated `floor((t0 * 1000 + sum of the earlier intervals) / 1000)`. The valid
/// beats of the session's quality class are candidates when `avg_night_hr_x100 / 100 - 5 < 60000 / ibi
/// < 230` (`avg_night_hr_x100` is 100 times the mean night heart rate, 0 for no lower limit). The
/// candidates' 25th, 50th and 75th percentiles give up to three rows with distinct times, or the median
/// alone when the candidates' population variance is below 2.
pub fn session_rows(t0: i64, t_end: i64, beats: &[Beat], avg_night_hr_x100: u32) -> Vec<Row> {
    let beats = &beats[..beats.len().min(MAX_BEATS)];
    let n = beats.len();
    if n == 0 {
        return vec![];
    }
    let mut ts = Vec::with_capacity(n);
    let mut acc = t0 * 1000;
    ts.push(t0);
    for b in &beats[..n - 1] {
        acc += b.ibi_ms as i64;
        ts.push(acc.div_euclid(1000));
    }
    let (quality, maxcat) = quality_of(beats);
    let Some(quality) = quality else { return vec![] };
    let valid = beats.iter().filter(|b| b.quality == 1).count();
    let ibi_quality = ((valid as f32 / n as f32) * 100.0).round() as u32;
    let dur = t_end - t0;
    let duration_code = if !(1..=180).contains(&dur) {
        0
    } else if dur >= 66 {
        2
    } else {
        1
    };
    let lo_cut = avg_night_hr_x100 as f64 / 100.0 - 5.0;
    let mut cands: Vec<Row> = Vec::new();
    for (k, b) in beats.iter().enumerate() {
        let in_class = match quality {
            Quality::Good => b.category == 0,
            Quality::Average => b.category < 2,
            Quality::Bad => b.category <= maxcat,
        };
        if b.quality != 1 || !in_class || b.ibi_ms == 0 {
            continue;
        }
        let bf = 60000.0f32 / b.ibi_ms as f32;
        if bf < 230.0 && lo_cut < bf as f64 {
            cands.push(Row { unix_s: ts[k], bpm: bf.round() as u32, quality, duration_code, ibi_quality });
        }
    }
    if cands.is_empty() {
        return vec![];
    }
    cands.sort_by_key(|c| (c.bpm, c.unix_s as u32));
    let (low, med, high) = (pick(&cands, 25), pick(&cands, 50), pick(&cands, 75));
    let len = cands.len() as f32;
    let mut mean = 0.0f32;
    for c in &cands {
        mean += c.bpm as f32;
    }
    mean /= len;
    let mut var = 0.0f32;
    for c in &cands {
        let d = c.bpm as f32 - mean;
        var += d * d;
    }
    var /= len;
    let mut out = vec![med];
    if var >= 2.0 {
        if low.unix_s != med.unix_s {
            out.push(low);
        }
        if high.unix_s != med.unix_s && high.unix_s != low.unix_s {
            out.push(high);
        }
        out.sort_by_key(|r| r.unix_s);
    }
    out
}

/// The night heart rate of the lower bpm limit, times 100: the mean over the given sleeps (the longest
/// sleep of each day of the last 7, today included) of each sleep's mean heart-rate sample, zero samples
/// left out, rounded; 0 without a sleep with samples.
pub fn night_hr_x100(sleeps: &[&[u32]]) -> u32 {
    let means: Vec<f64> = sleeps
        .iter()
        .filter_map(|s| {
            let v: Vec<u32> = s.iter().copied().filter(|&b| b > 0).collect();
            (!v.is_empty()).then(|| v.iter().map(|&b| b as f64).sum::<f64>() / v.len() as f64)
        })
        .collect();
    if means.is_empty() {
        return 0;
    }
    (means.iter().sum::<f64>() / means.len() as f64 * 100.0).round() as u32
}

/// Whole Unix seconds of ring time `ds`: the latest anchor at or before it, `unix + floor((ds - anchor
/// ds) / 10)`. `anchors` are sorted by ring time.
fn unix_at(anchors: &[Anchor], ds: i64) -> Option<i64> {
    let i = anchors.partition_point(|a| a.ds <= ds).checked_sub(1)?;
    let a = anchors[i];
    Some(a.unix + (ds - a.ds).div_euclid(10))
}

/// The session variant of a `feature_session` version byte: 0, 1, 2, 3, 3, 4 for versions 0 to 5 and 4
/// above. A start of variant 0 or 1 opens no session.
fn variant(version: i64) -> i64 {
    [0, 1, 2, 3, 3, 4].get(version as usize).copied().unwrap_or(4)
}

/// The awake rows of decoded events `(ring ds, tag, decoded json)`: `0x6c` with feature 2 opens a
/// session at status 1 and closes it at any other status, and the `0x80` beats in between belong to it.
/// `anchors` are the ring-written time syncs (phone anchors left out). `avg_night_hr_x100(t0)` gives the
/// lower bpm limit's night heart rate for a session starting at `t0` ([`night_hr_x100`] of the week
/// before the last initialization, which applies to every session until the next one).
pub fn awake_rows(
    events: &[(i64, u8, String)],
    anchors: &[Anchor],
    avg_night_hr_x100: &dyn Fn(i64) -> u32,
) -> Vec<Row> {
    let mut anchors = anchors.to_vec();
    anchors.sort_by_key(|a| a.ds);
    let mut ev: Vec<&(i64, u8, String)> = events.iter().filter(|e| matches!(e.1, 0x6c | 0x80)).collect();
    ev.sort_by_key(|e| e.0);
    let mut out = Vec::new();
    let mut open: Option<(i64, Vec<Beat>)> = None;
    for (ds, tag, json) in ev {
        let Ok(v) = serde_json::from_str::<Value>(json) else { continue };
        if *tag == 0x6c {
            if v["feature_id"].as_i64() != Some(DAYTIME_HR_FEATURE) {
                continue;
            }
            if v["session_status"].as_i64() == Some(1) {
                open = (variant(v["version"].as_i64().unwrap_or(0)) >= 2)
                    .then(|| unix_at(&anchors, *ds))
                    .flatten()
                    .map(|t0| (t0, Vec::new()));
            } else if let Some((t0, beats)) = open.take() {
                if let Some(t1) = unix_at(&anchors, *ds) {
                    out.extend(session_rows(t0, t1, &beats, avg_night_hr_x100(t0)));
                }
            }
        } else if let Some((_, beats)) = open.as_mut() {
            let ibi = v["ibi_ms"].as_array();
            let q = v["quality"].as_array();
            let c = v["validity"].as_array();
            if let (Some(ibi), Some(q), Some(c)) = (ibi, q, c) {
                for ((i, q), c) in ibi.iter().zip(q).zip(c) {
                    beats.push(Beat {
                        ibi_ms: i.as_u64().unwrap_or(0) as u16,
                        quality: q.as_u64().unwrap_or(0) as u8,
                        category: c.as_u64().unwrap_or(0) as u8,
                    });
                }
            }
        }
    }
    out
}

/// The rest rows: the 5-minute heart rate of `hrv_event` (`0x5d`) as (whole Unix seconds, bpm). Value i of
/// an event with k values at ring time `ds` is dated `unix_at(ds) - (k - i) * 300`; zero values are left
/// out. The HRV of the rest rows is not given here.
pub fn rest_rows(events: &[(i64, u8, String)], anchors: &[Anchor]) -> Vec<(i64, u32)> {
    let mut anchors = anchors.to_vec();
    anchors.sort_by_key(|a| a.ds);
    let mut out = Vec::new();
    for (ds, _, json) in events.iter().filter(|e| e.1 == 0x5d) {
        let (Ok(v), Some(t)) = (serde_json::from_str::<Value>(json), unix_at(&anchors, *ds)) else { continue };
        let Some(hr) = v["hr_bpm"].as_array() else { continue };
        let k = hr.len() as i64;
        for (i, b) in hr.iter().enumerate() {
            let bpm = b.as_u64().unwrap_or(0) as u32;
            if bpm > 0 {
                out.push((t - (k - i as i64) * 300, bpm));
            }
        }
    }
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beat(ibi_ms: u16, quality: u8, category: u8) -> Beat {
        Beat { ibi_ms, quality, category }
    }

    #[test]
    fn still_session_gives_three_rows() {
        // 20 valid still beats from 600 to 790 ms: Good, wide spread
        let beats: Vec<Beat> = (0..20).map(|k| beat(600 + 10 * k, 1, 0)).collect();
        let rows = session_rows(1_000, 1_100, &beats, 0);
        assert_eq!(rows.len(), 3);
        assert!(rows.iter().all(|r| r.quality == Quality::Good && r.duration_code == 2 && r.ibi_quality == 100));
        assert!(rows.windows(2).all(|w| w[0].unix_s < w[1].unix_s));
        // the median of 20 bpm values from 60000/790 to 60000/600
        let mut bpms: Vec<u32> = beats.iter().map(|b| (60000.0f32 / b.ibi_ms as f32).round() as u32).collect();
        bpms.sort();
        assert!(rows.iter().any(|r| r.bpm == ((bpms[9] + bpms[10]) as f32 / 2.0).round() as u32));
    }

    #[test]
    fn steady_session_gives_the_median_only() {
        let beats: Vec<Beat> = (0..15).map(|_| beat(750, 1, 0)).collect();
        let rows = session_rows(1_000, 1_030, &beats, 0);
        assert_eq!(rows, vec![Row { unix_s: 1_005, bpm: 80, quality: Quality::Good, duration_code: 1, ibi_quality: 100 }]);
    }

    #[test]
    fn quality_classes_and_cutoff() {
        // 8 valid beats of category 1: Average
        let avg: Vec<Beat> = (0..8).map(|_| beat(1000, 1, 1)).chain((0..2).map(|_| beat(1000, 0, 0))).collect();
        let rows = session_rows(0, 200, &avg, 0);
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].quality, rows[0].bpm, rows[0].duration_code, rows[0].ibi_quality), (Quality::Average, 60, 0, 80));
        // a night heart rate of 70 removes every beat at 60 bpm
        assert!(session_rows(0, 200, &avg, 7000).is_empty());
        // 7 beats of category 3: Bad with maxcat 3; 6 beats give no output
        let bad: Vec<Beat> = (0..7).map(|_| beat(1000, 1, 3)).collect();
        assert_eq!(session_rows(0, 10, &bad, 0)[0].quality, Quality::Bad);
        assert!(session_rows(0, 10, &bad[..6], 0).is_empty());
    }

    #[test]
    fn sessions_from_decoded_events() {
        let anchors = [Anchor { ds: 0, unix: 1_000_000 }];
        let ibi = |n: usize| {
            format!(
                r#"{{"ibi_ms":[{}],"quality":[{}],"validity":[{}]}}"#,
                vec!["750"; n].join(","),
                vec!["1"; n].join(","),
                vec!["0"; n].join(",")
            )
        };
        let fs = |status: i64, version: i64| {
            format!(r#"{{"feature_id":2,"session_status":{status},"version":{version}}}"#)
        };
        let events = vec![
            (100, 0x6c, fs(1, 4)),
            (150, 0x80, ibi(7)),
            (200, 0x80, ibi(7)),
            (500, 0x6c, fs(3, 4)),
            (600, 0x80, ibi(7)), // outside a session
            (700, 0x6c, fs(1, 1)), // variant 1: no session
            (800, 0x80, ibi(7)),
            (900, 0x6c, fs(3, 1)),
        ];
        let rows = awake_rows(&events, &anchors, &|_| 0);
        // t0 = 1_000_010, end 1_000_050: 40 s, 14 steady beats; the median is beat 6 (position 6.5, floor)
        assert_eq!(rows, vec![Row { unix_s: 1_000_014, bpm: 80, quality: Quality::Good, duration_code: 1, ibi_quality: 100 }]);
    }

    #[test]
    fn night_hr_is_a_mean_of_sleep_means() {
        assert_eq!(night_hr_x100(&[]), 0);
        assert_eq!(night_hr_x100(&[&[0, 0]]), 0);
        // means 55 and 60.5 (the zero sample is left out): 57.75
        assert_eq!(night_hr_x100(&[&[50, 60, 55], &[60, 0, 61]]), 5775);
        assert_eq!(night_hr_x100(&[&[58, 59, 59]]), 5867);
    }

    #[test]
    fn rest_rows_end_at_the_event() {
        let anchors = [Anchor { ds: 0, unix: 1_000_000 }];
        let events = vec![(18_000, 0x5d, r#"{"hr_bpm":[60,0,62],"rmssd_ms":[40,0,41]}"#.to_string())];
        assert_eq!(rest_rows(&events, &anchors), vec![(1_000_900, 60), (1_001_500, 62)]);
    }
}
