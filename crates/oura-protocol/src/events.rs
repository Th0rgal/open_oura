//! Ring history events.
//!
//! Each event frame is `tag | length | payload`, where the payload begins with a
//! 4-byte little-endian timestamp (deciseconds) followed by an event-specific
//! body. The *body* layout is produced by the ring's native parser
//! (`libringeventparser.so`) and is NOT part of the decompiled Java, so this
//! crate stores every event body **raw and lossless** and decodes the envelope
//! plus the bodies whose format has been recovered by correlating captured bytes
//! against the protobuf field shapes (temperatures, time-sync, state/wear text,
//! debug ASCII). New decoders can be added in [`decode_body`] without re-syncing,
//! because the raw bytes are always retained.

use serde::{Deserialize, Serialize};

use crate::protocol::Packet;

/// A single history event with its envelope decoded and body retained raw.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RingEvent {
    pub tag: u8,
    pub name: &'static str,
    /// Envelope timestamp (deciseconds), as reported by the ring.
    pub timestamp: u32,
    /// Event-specific body (payload after the 4-byte timestamp).
    pub body: Vec<u8>,
    /// Best-effort structured decode, when the body format is known.
    pub decoded: Option<serde_json::Value>,
}

impl RingEvent {
    /// Build an event from a parsed history-event packet (tag >= 0x41).
    pub fn from_packet(packet: &Packet) -> RingEvent {
        let p = &packet.payload;
        let timestamp = if p.len() >= 4 {
            u32::from_le_bytes([p[0], p[1], p[2], p[3]])
        } else {
            0
        };
        let body = if p.len() > 4 {
            p[4..].to_vec()
        } else {
            Vec::new()
        };
        let name = event_name(packet.tag);
        let decoded = decode_body(packet.tag, &body);
        RingEvent {
            tag: packet.tag,
            name,
            timestamp,
            body,
            decoded,
        }
    }
}

/// Decode an event body for a given tag. Public entry point for re-decoding
/// events already stored raw (e.g. after adding new decoders).
pub fn decode_event_body(tag: u8, body: &[u8]) -> Option<serde_json::Value> {
    decode_body(tag, body)
}

/// Best-effort decode of an event body. Unknown bodies are intentionally left raw
/// (see module docs). Returns `None` when we don't (yet) understand the layout.
///
/// The layouts below were recovered by correlating real captured bodies against
/// the protobuf field shapes; each is covered by a test using captured bytes.
fn decode_body(tag: u8, body: &[u8]) -> Option<serde_json::Value> {
    match tag {
        // ring_start: boot record — reason word then the firmware/bootloader/API
        // version triplets (same values `DeviceInfo` reports).
        0x41 => decode_ring_start(body),
        // time_sync: u32 LE unix timestamp (plus trailing timezone bytes).
        0x42 => decode_time_sync(body),
        // user_information: one byte each of the anthropometric profile ecore's
        // metabolic algorithms consume. Field meanings inferred, see the fn doc.
        0x5c => decode_user_information(body),
        // debug_event: ASCII strings (e.g. "git;ca22327", "SNH;XXXX").
        0x43 => decode_ascii(body),
        // debug_data: ASCII when printable, else binary DebugData subtypes
        // (charging/battery/…) dispatched on the first byte (parse_api_debug_data).
        0x61 => decode_debug_data(body),
        // state_change / wear_event: one state byte then an ASCII description.
        0x45 | 0x53 => decode_state_text(body),
        // temp_event (7 probes), temp_period, sleep_temp_event: int16 LE centi-°C.
        0x46 | 0x69 | 0x75 => decode_temperatures(body),
        // hrv_event: N pairs of (u8 avg HR bpm, u8 avg RMSSD ms), one per 5 min.
        0x5d => decode_hrv(body),
        // green_ibi_quality_event (Ring 5 tag 0x80): green-LED IBI + quality stream.
        0x80 => decode_green_ibi_quality(body),
        // ambient_event / eda: u16 LE samples, one per 5 min.
        0x59 => decode_u16_samples(body, "ambient"),
        // ehr_acm_intensity_event: up to 7 u16 LE intensity values (a closing event
        // of a workout can hold fewer than 7).
        0x74 => decode_u16_samples(body, "intensity"),
        // ehr_trace_event: counter, trace type, then (freq1, freq2, 10x POV) triples.
        0x73 => decode_ehr_trace(body),
        // activity_information: state byte + per-bin MET levels.
        0x50 => decode_activity_info(body),
        // spo2_event: one SpO2 % per sample (1 Hz).
        0x6f => decode_spo2(body),
        // sleep_phase_information / details / data: 2-bit hypnogram codes.
        0x4b | 0x4e | 0x5a => decode_sleep_phases(body),
        // motion_event: orientation + per-axis average motion + intensity.
        0x47 => decode_motion(body),
        // bedtime_period: detected sleep window (start/end ring deciseconds).
        0x76 => decode_bedtime_period(body),
        // sleep_acm_period: 6 accelerometer MAD statistics (fixed-point floats).
        0x72 => decode_sleep_acm_period(body),
        // sleep_period_information_2: one per-window sleep sample (HR, breathing,
        // motion, sleep state, …). From the native `parse_api_sleep_period_info`.
        0x6a => decode_sleep_period_info(body),
        // spo2_r_pi_event (Ring 5 tag 0x8b): SpO2 R-ratio + perfusion index.
        0x8b => decode_spo2_r_pi(body),
        // cva_raw_ppg_data (tag 0x81): raw PPG for cardiovascular age, emitted when
        // cva_ppg (CAP_CVA_PPG_SAMPLER) is on. Body is a delta stream with 0x80
        // absolute-sample markers.
        0x81 => decode_cva_raw_ppg(body),
        // rtc_beacon: precise unix-second wall-clock anchor (Ring 4/5 captures).
        0x85 => decode_rtc_beacon(body),
        // ibi_and_amplitude_event: 14-byte packed 6× (IBI delta ms, amplitude).
        0x60 => decode_ibi_amplitude(body),
        // alert_event: single alert-type byte.
        0x56 => decode_first_byte(body, "alert_type"),
        // motion_period: header byte + packed 2-bit motion levels (4/byte, MSB-first).
        // From the native parser `parse_api_motion_period @ 0x3c7cd8`.
        0x6b => decode_motion_period(body),
        // feature_session: [feature_id][session_status][optional u16 value].
        // From `parse_api_feature_session @ 0x3c1de0`.
        0x6c => decode_feature_session(body),
        // BLE/radio telemetry + self-test diagnostics. Identified from the native
        // parser registration table; bodies preserved (layouts are device-internal).
        0x5b => decode_telemetry(body, "ble_connection_ind"), // parse_api_ble_connection_ind @ 0x3c6118
        0x79 => decode_telemetry(body, "self_test_data"), // parse_api_selftest_data_event @ 0x3ca74c
        0x82 => decode_telemetry(body, "scan_start"),     // parse_api_scan_start @ 0x3cbe20
        0x83 => decode_telemetry(body, "scan_end"),       // parse_api_scan_end @ 0x3cc43c
        // ── Ported from the native parser, NOT YET VALIDATED against captured
        //    bytes (these event types haven't appeared in our syncs). Each emits
        //    `"_status":"unvalidated"`; drop it once confirmed on a real sample.
        0x49 => decode_sleep_summary_1(body), // parse_api_sleep_summary_1 @ 0x3c74d8
        0x4c => decode_sleep_summary_2(body), // parse_api_sleep_summary_2 @ 0x3c76c8
        0x4f => decode_sleep_summary_3(body), // parse_api_sleep_summary_3 @ 0x3c78bc
        0x58 => decode_sleep_summary_4(body), // parse_api_sleep_summary_4 @ 0x3c7ad8
        0x7e => decode_real_steps(body),
        0x7f => decode_real_steps_part2(body),
        0x86 => decode_aohr(body),              // parse_api_aohr_event @ 0x3cd4f0
        0x84 => decode_ambient(body),           // parse_api_ambient_event @ 0x3cefb4
        0x87 => decode_atlas_metadata(body),    // parse_api_atlas_metadata @ 0x3c3c9c
        0x88 => decode_atlas_raw_bioz(body),    // parse_atlas_raw_data @ 0x3c4c08
        _ => None,
    }
}

/// Decode an `hrv_event` body: pairs of `(avg_hr_bpm, avg_rmssd_ms)`, one sample
/// per 5-minute window. Layout confirmed from the ring's native parser
/// (`parse_api_hrv_event`): each sample is two bytes, even body length.
fn decode_hrv(body: &[u8]) -> Option<serde_json::Value> {
    if body.is_empty() || !body.len().is_multiple_of(2) {
        return None;
    }
    let hr: Vec<u8> = body.iter().step_by(2).copied().collect();
    let rmssd: Vec<u8> = body.iter().skip(1).step_by(2).copied().collect();
    Some(serde_json::json!({
        "hr_bpm": hr,
        "rmssd_ms": rmssd,
        "interval_min": 5,
    }))
}

fn decode_ascii(body: &[u8]) -> Option<serde_json::Value> {
    let text = String::from_utf8_lossy(body)
        .trim_end_matches('\0')
        .trim()
        .to_string();
    if text.is_empty() {
        None
    } else {
        Some(serde_json::json!({ "ascii": text }))
    }
}

/// `ring_start` (tag `0x41`): the boot record the ring emits once on start-up
/// (observed right after a factory reset).
///
/// Layout recovered by correlating a captured body against the `DeviceInfo`
/// response read from the *same* ring over `0x08`: bytes 5..14 are byte-for-byte
/// the firmware, bootloader and API version triplets that command reports, in
/// that order. The leading `u32` and the byte at offset 4 are not identified —
/// only one sample has been observed, so they are surfaced verbatim rather than
/// guessed at.
///
/// `[u32 LE reason][u8 unknown][fw a.b.c][bootloader a.b.c][api a.b.c]`
fn decode_ring_start(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 14 {
        return None;
    }
    let v3 = |s: &[u8]| {
        s.iter()
            .map(|b| b.to_string())
            .collect::<Vec<_>>()
            .join(".")
    };
    Some(serde_json::json!({
        "reason": u32::from_le_bytes([body[0], body[1], body[2], body[3]]),
        "unknown_byte_4": body[4],
        "firmware_version": v3(&body[5..8]),
        "bootloader_version": v3(&body[8..11]),
        "api_version": v3(&body[11..14]),
    }))
}

fn decode_time_sync(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 4 {
        return None;
    }
    let unix = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
    if body.get(4..) == Some(b"phone") {
        Some(serde_json::json!({ "unix_time": unix, "source": "phone" }))
    } else {
        Some(serde_json::json!({ "unix_time": unix }))
    }
}

/// `user_information` (tag `0x5c`): the anthropometric profile the ring keeps for
/// its on-device metabolic algorithms — one byte per field.
///
/// The field meanings are **inferred**, not recovered from a native parser, so the
/// body is reported with `"_status":"inferred"`. The basis: ecore's
/// `vo2max_jackson(age, female, weight_kg)` and `bmr_schofield(age, sex, weight_kg)`
/// (ported in `oura-analysis::ported::metabolic`) take exactly these inputs, and
/// the sleep-score limits are initialised "from age byte" (`init_limits_v2 @
/// 0x1f5b20`). On the one captured sample the sex byte is `2` — neither male (0)
/// nor female (1), but the value `bmr_schofield` documents as "anything else",
/// the unset path that averages both sexes. That sample came from a ring that had
/// just been factory reset, so the values read as firmware defaults (40 y, 75 kg,
/// 176 cm) rather than a real user profile.
///
/// `height_cm` is the least certain field: no ported algorithm consumes it
/// (`steps_to_meters` uses a fixed 0.762 m stride, not a height-derived one).
///
/// `[u8 age_years][u8 weight_kg][u8 sex][u8 height_cm]`
fn decode_user_information(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 4 {
        return None;
    }
    let sex = match body[2] {
        0 => "male",
        1 => "female",
        _ => "unspecified",
    };
    Some(serde_json::json!({
        "age_years": body[0],
        "weight_kg": body[1],
        "sex_code": body[2],
        "sex": sex,
        "height_cm": body[3],
        "_status": "inferred",
    }))
}

fn decode_state_text(body: &[u8]) -> Option<serde_json::Value> {
    if body.is_empty() {
        return None;
    }
    let text = String::from_utf8_lossy(&body[1..])
        .trim_end_matches('\0')
        .trim()
        .to_string();
    Some(serde_json::json!({ "state": body[0], "text": text }))
}

/// Decode a body of one or more little-endian `i16` temperatures in centi-degrees
/// Celsius. Returns `None` if the length is odd or any value falls outside a
/// plausible sensor range, leaving the body stored raw rather than mis-decoded.
fn decode_temperatures(body: &[u8]) -> Option<serde_json::Value> {
    if body.is_empty() || !body.len().is_multiple_of(2) {
        return None;
    }
    let mut temps = Vec::with_capacity(body.len() / 2);
    for c in body.chunks_exact(2) {
        let centi = i16::from_le_bytes([c[0], c[1]]);
        let celsius = centi as f64 / 100.0;
        if !(-40.0..=85.0).contains(&celsius) {
            return None;
        }
        temps.push((celsius * 100.0).round() / 100.0);
    }
    Some(serde_json::json!({ "temps_c": temps }))
}

/// `green_ibi_quality_event` (Ring 5 tag `0x80`): green-LED inter-beat intervals
/// with a quality flag. Per the native `parse_api_green_ibi_quality_event`, each
/// sample is two bytes: `ibi_ms = (b1 & 7) | (b0 << 3)`, `quality = (b1>>3)&3`,
/// `flag = b1>>5`. We also surface heart rate from good-quality, plausible beats.
fn decode_green_ibi_quality(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 2 {
        return None;
    }
    let mut ibi_ms = Vec::new();
    let mut quality = Vec::new();
    let mut hr_bpm = Vec::new();
    for p in body.chunks_exact(2) {
        let ibi = ((p[1] & 0x07) as u16) | ((p[0] as u16) << 3);
        let q = (p[1] >> 3) & 0x03;
        if q == 1 && (300..=2000).contains(&ibi) {
            hr_bpm.push(60_000u32 / ibi as u32);
        }
        ibi_ms.push(ibi);
        quality.push(q);
    }
    Some(serde_json::json!({ "ibi_ms": ibi_ms, "quality": quality, "hr_bpm": hr_bpm }))
}

/// A body of little-endian `u16` samples under a single key (ambient, intensity).
fn decode_u16_samples(body: &[u8], key: &str) -> Option<serde_json::Value> {
    if body.is_empty() || !body.len().is_multiple_of(2) {
        return None;
    }
    let v: Vec<u16> = body
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    Some(serde_json::json!({ key: v }))
}

/// `cva_raw_ppg_data` (tag 0x81): raw PPG ADC samples. The stream is stateful
/// across records: `0x80` marks the next three bytes as a signed 24-bit absolute
/// sample, all other bytes are signed i8 deltas from the previous sample. This
/// stateless event decoder starts from zero for each body; streaming callers that
/// need exact continuity should carry the last value across adjacent `0x81`
/// records.
fn decode_cva_raw_ppg(body: &[u8]) -> Option<serde_json::Value> {
    if body.is_empty() {
        return None;
    }
    let mut samples = Vec::new();
    let mut acc: i32 = 0;
    let mut i = 0usize;
    let mut absolutes = 0usize;
    while i < body.len() {
        let b = body[i];
        if b == 0x80 && i + 3 < body.len() {
            let raw =
                (body[i + 1] as u32) | ((body[i + 2] as u32) << 8) | ((body[i + 3] as u32) << 16);
            acc = if raw & 0x80_0000 != 0 {
                (raw | 0xff00_0000) as i32
            } else {
                raw as i32
            };
            samples.push(acc);
            absolutes += 1;
            i += 4;
        } else {
            acc += i32::from(b as i8);
            samples.push(acc);
            i += 1;
        }
    }
    Some(
        serde_json::json!({ "ppg_samples": samples, "n": samples.len(), "absolute_markers": absolutes }),
    )
}

/// `rtc_beacon` (tag 0x85): high-precision wall-clock anchor, 1-second granular.
fn decode_rtc_beacon(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 10 {
        return None;
    }
    let unix = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
    let trailer = u16::from_le_bytes([body[8], body[9]]);
    Some(serde_json::json!({
        "unix_time": unix,
        "trailer": trailer,
    }))
}

/// `activity_information`: a state byte followed by per-bin MET levels. The native
/// `parse_api_activity_info_event` scales each byte `b<128 -> b*0.1`, else
/// `12.8 + (b-128)*0.2` MET.
fn decode_activity_info(body: &[u8]) -> Option<serde_json::Value> {
    let (&state, mets) = body.split_first()?;
    let met: Vec<f64> = mets
        .iter()
        .map(|&b| {
            let m = if b < 0x80 {
                b as f64 * 0.1
            } else {
                12.8 + (b as f64 - 128.0) * 0.2
            };
            (m * 100.0).round() / 100.0
        })
        .collect();
    Some(serde_json::json!({ "state": state, "met": met }))
}

/// `spo2_event`: a header byte then one SpO2 % per sample (1 Hz). A trailing
/// `0xff` is a "continued" sentinel, not a sample.
fn decode_spo2(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 2 {
        return None;
    }
    let mut end = body.len();
    if body[end - 1] == 0xff {
        end -= 1;
    }
    let spo2: Vec<u8> = body[1..end].to_vec();
    if spo2.is_empty() {
        return None;
    }
    Some(serde_json::json!({ "spo2_percent": spo2 }))
}

/// Sleep-stage hypnogram: a header byte then 2-bit phase codes (4 per byte,
/// MSB-first). Enum from the native `SleepPhase_OSSAv1`. A Gen 3 Horizon
/// (fw 3.4.3) emits `sleep_phase_data` (`0x5a`) as numbered 14-byte pages:
/// the header counts pages, each page holds 52 epochs of 30 s.
fn decode_sleep_phases(body: &[u8]) -> Option<serde_json::Value> {
    const PHASE: [&str; 4] = ["deep", "light", "rem", "awake"];
    if body.len() < 2 {
        return None;
    }
    let mut phases = Vec::new();
    for &b in &body[1..] {
        for shift in [6u8, 4, 2, 0] {
            phases.push(PHASE[((b >> shift) & 0x03) as usize]);
        }
    }
    Some(serde_json::json!({ "header": body[0], "phases": phases }))
}

/// `ibi_and_amplitude_event` (tag `0x60`): a fixed 14-byte packet holding 6
/// inter-beat intervals (ms) and PPG amplitudes, bit-packed per the native
/// `parse_api_ibi_and_amplitude_event`. Layout ported from the decompiled bit
/// extraction. Overnight medians are right (41 bpm on Ring 4), but both Ring 4
/// and a Gen 3 Horizon show 7-13 % of beats above 100 bpm during sleep, and
/// the native output carries no per-beat quality flag, so the fast tail is
/// either unfiltered ring beats or a partly wrong low-bit layout. Treat
/// `hr_bpm` as raw; `green_ibi_quality` (`0x80`) is the cleaner series.
fn decode_ibi_amplitude(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() != 14 {
        return None;
    }
    let b = body;
    let ibi_ms = [
        ((b[6] & 1) as u16) | ((b[0] as u16) << 3) | ((b[12] >> 5) & 6) as u16,
        ((b[7] & 1) as u16) | ((b[1] as u16) << 3) | ((b[12] >> 3) & 6) as u16,
        ((b[8] & 1) as u16) | ((b[2] as u16) << 3) | ((b[12] >> 1) & 6) as u16,
        ((b[9] & 1) as u16) | ((b[3] as u16) << 3) | (((b[12] & 3) << 1) as u16),
        ((b[10] & 1) as u16) | ((b[4] as u16) << 3) | ((b[13] >> 5) & 6) as u16,
        ((b[11] & 1) as u16) | ((b[5] as u16) << 3) | ((b[13] >> 3) & 6) as u16,
    ];
    let shift = if (b[13] & 0x0f) == 7 {
        0
    } else {
        (b[13] & 0x0f) + 1
    };
    let amplitude: Vec<u32> = (0..6).map(|k| ((b[6 + k] >> 1) as u32) << shift).collect();
    // heart rate from plausible beats (validated on overnight data ~ median 41 bpm)
    let hr_bpm: Vec<u16> = ibi_ms
        .iter()
        .filter(|&&i| (300..=2000).contains(&i))
        .map(|&i| 60_000 / i)
        .collect();
    Some(serde_json::json!({ "ibi_ms": ibi_ms, "amplitude": amplitude, "hr_bpm": hr_bpm }))
}

/// `spo2_r_pi_event` (Ring 5 tag `0x8b`): a header byte then 3-byte samples of
/// `(R-ratio: u16 big-endian / 16384, perfusion index: u8/255 × 0.05)`. The R
/// ratio feeds Oura's (proprietary) SpO2 curve; we surface R and PI directly.
fn decode_spo2_r_pi(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 4 || !(body.len() - 1).is_multiple_of(3) {
        return None;
    }
    let mut r = Vec::new();
    let mut pi = Vec::new();
    let mut o = 1;
    while o + 3 <= body.len() {
        let rv = u16::from_be_bytes([body[o], body[o + 1]]) as f64 / 16384.0;
        r.push((rv * 1000.0).round() / 1000.0);
        pi.push(((body[o + 2] as f64 / 255.0 * 0.05) * 10000.0).round() / 10000.0);
        o += 3;
    }
    Some(serde_json::json!({ "r": r, "perfusion_index": pi }))
}

/// `sleep_acm_period` (tag `0x72`): six accelerometer MAD statistics packed as
/// fixed-point — three `int + frac/255` values, then three `12-bit/4095 + nibble`
/// values, per the native `parse_api_sleep_acm_period`.
fn decode_sleep_acm_period(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 12 {
        return None;
    }
    let r4 = |v: f64| (v * 10000.0).round() / 10000.0;
    let fp = |frac: u8, intg: u8| intg as f64 + frac as f64 / 255.0;
    let q12 = |lo: u8, hi: u8| {
        ((lo as u16 | ((hi as u16 & 0x0f) << 8)) as f64 / 4095.0) + (hi >> 4) as f64
    };
    let vals = [
        r4(fp(body[0], body[1])),
        r4(fp(body[2], body[3])),
        r4(fp(body[4], body[5])),
        r4(q12(body[6], body[7])),
        r4(q12(body[8], body[9])),
        r4(q12(body[10], body[11])),
    ];
    Some(serde_json::json!({ "acm_mad": vals }))
}

/// `sleep_period_information_2` (tag `0x6a`): one per-window sleep sample. From
/// the native `EventParser::parse_api_sleep_period_info @ 0x2affd8`, which reads a
/// fixed 10-byte body into a single `SleepPeriodInfo` entry (offsets, scales, and
/// range checks are taken byte-for-byte from that function):
///
/// | off | type    | field          | scale                         |
/// |-----|---------|----------------|-------------------------------|
/// | 0   | u8      | `average_hr`   | `× 0.5` (bpm)                 |
/// | 1   | i8      | `hr_trend`     | `× 0.0625`                    |
/// | 2   | u8      | `mzci`         | `× 0.0625`                    |
/// | 3   | u8      | `dzci`         | `× 0.0625`                    |
/// | 4   | u8      | `breath`       | `÷ 8` (breaths/min)           |
/// | 5   | u8      | `breath_v`     | `÷ 8`                         |
/// | 6   | u8      | `motion_count` | integer, native range `0..119`|
/// | 7   | i8      | `sleep_state`  | integer, native range `0..2`  |
/// | 8   | u16 LE  | `cv`           | `÷ 65536`                     |
///
/// The native parser throws `RepNumericRangeError` when `motion_count >= 120` or
/// `sleep_state >= 3`; we mirror that by rejecting the body (returning `None`) so a
/// corrupt frame is dropped rather than decoded. `mzci`/`dzci`/`cv` are Oura-
/// internal signal metrics kept under their protobuf names.
fn decode_sleep_period_info(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 10 {
        return None;
    }
    let motion_count = body[6];
    let sleep_state = body[7] as i8;
    // Native range guards (parse_api_sleep_period_info): reject out-of-range frames.
    if motion_count >= 120 || !(0..3).contains(&(sleep_state as i32)) {
        return None;
    }
    let r4 = |v: f64| (v * 10000.0).round() / 10000.0;
    let cv = u16::from_le_bytes([body[8], body[9]]);
    Some(serde_json::json!({
        "average_hr": r4(body[0] as f64 * 0.5),
        "hr_trend": r4(body[1] as i8 as f64 * 0.0625),
        "mzci": r4(body[2] as f64 * 0.0625),
        "dzci": r4(body[3] as f64 * 0.0625),
        "breath": r4(body[4] as f64 / 8.0),
        "breath_v": r4(body[5] as f64 / 8.0),
        "motion_count": motion_count,
        "sleep_state": sleep_state,
        "cv": r4(cv as f64 / 65536.0),
    }))
}

/// Parsed `motion_event` (tag `0x47`); see [`parse_motion_event`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MotionEvent {
    pub orientation: u8,
    pub motion_seconds: u8,
    pub avg_x: i32,
    pub avg_y: i32,
    pub avg_z: i32,
    /// Bit 7 of byte 4; false if byte 4 is absent.
    pub regularity: bool,
    pub low_intensity: Option<u8>,
    pub high_intensity: Option<u8>,
}

/// `motion_event` (tag `0x47`): a compact per-window motion summary. From the
/// native `parse_api_motion_events`: `b0>>5` = orientation, `b0&0x1f` =
/// motion-seconds, then three signed `i8` average-axis values scaled ×8, and
/// optional low/high intensity bytes (bits 0 to 5; bit 6 set is a parse error). Byte 4 bit 7
/// is `regularity`. Field names are best-effort (axis order is inferred from the struct layout).
pub fn parse_motion_event(body: &[u8]) -> Option<MotionEvent> {
    if body.len() < 4 {
        return None;
    }
    let intensity = |i: usize| match body.get(i) {
        Some(b) if b & 0x40 != 0 => Err(()),
        Some(b) => Ok(Some(b & 0x3f)),
        None => Ok(None),
    };
    let low_intensity = intensity(4).ok()?;
    let high_intensity = if body.len() >= 5 { intensity(5).ok()? } else { None };
    Some(MotionEvent {
        orientation: body[0] >> 5,
        motion_seconds: body[0] & 0x1f,
        avg_x: (body[1] as i8 as i32) * 8,
        avg_y: (body[2] as i8 as i32) * 8,
        avg_z: (body[3] as i8 as i32) * 8,
        regularity: body.get(4).is_some_and(|b| b & 0x80 != 0),
        low_intensity,
        high_intensity,
    })
}

fn decode_motion(body: &[u8]) -> Option<serde_json::Value> {
    let e = parse_motion_event(body)?;
    let mut v = serde_json::json!({
        "orientation": e.orientation,
        "motion_seconds": e.motion_seconds,
        "avg_x": e.avg_x,
        "avg_y": e.avg_y,
        "avg_z": e.avg_z,
        "regularity": e.regularity as u8,
    });
    if let Some(low) = e.low_intensity {
        v["low_intensity"] = low.into();
    }
    if let Some(high) = e.high_intensity {
        v["high_intensity"] = high.into();
    }
    Some(v)
}

/// `bedtime_period` (tag `0x76`): the ring's detected sleep window as two `u32`
/// little-endian ring timestamps (deciseconds). Produced by sleep analysis.
fn decode_bedtime_period(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 8 {
        return None;
    }
    let start = u32::from_le_bytes([body[0], body[1], body[2], body[3]]);
    let end = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
    let hours = end.saturating_sub(start) as f64 / 10.0 / 3600.0;
    Some(serde_json::json!({
        "bedtime_start_ds": start,
        "bedtime_end_ds": end,
        "duration_hours": (hours * 100.0).round() / 100.0,
    }))
}

/// A single leading byte under a named key.
fn decode_first_byte(body: &[u8], key: &str) -> Option<serde_json::Value> {
    body.first().map(|&b| serde_json::json!({ key: b }))
}

/// Map an event tag to its name. Mirrors the Android app's event taxonomy.
/// `motion_period` (tag `0x6b`): a compact activity timeline. The header byte
/// packs `type` (bits 6-7), the sample count of the final byte (bits 4-5), and a
/// low nibble; each subsequent byte holds four 2-bit motion levels (0-3), MSB
/// first. Layout from the native parser `parse_api_motion_period @ 0x3c7cd8`.
fn decode_motion_period(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 2 {
        return None;
    }
    let header = body[0];
    let period_type = header >> 6;
    let low_nibble = header & 0x0f;
    let last_count = ((header >> 4) & 0x03) as usize;
    let mut levels: Vec<u8> = Vec::new();
    for (i, &b) in body[1..].iter().enumerate() {
        let n = if i == body.len() - 2 { last_count } else { 4 };
        for k in 0..n {
            levels.push((b >> (6 - 2 * k)) & 0x03);
        }
    }
    Some(serde_json::json!({
        "period_type": period_type,
        "low_nibble": low_nibble,
        "motion_levels": levels,
    }))
}

/// `feature_session` (tag `0x6c`): start/stop markers for an on-ring measurement
/// feature. `feature_id` (byte 0, < 8), `session_status` (byte 1, 0-12), and an
/// optional `value` (u16 LE) for feature-specific payloads. From the native parser
/// `parse_api_feature_session @ 0x3c1de0`.
fn decode_feature_session(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 2 {
        return None;
    }
    let mut v = serde_json::json!({
        "feature_id": body[0],
        "session_status": body[1],
    });
    if let Some(name) = session_status_name(body[1]) {
        v["status_name"] = serde_json::json!(name);
    }
    if body.len() >= 4 {
        v["value"] = serde_json::json!(u16::from_le_bytes([body[2], body[3]]));
    }
    if body.len() > 2 {
        v["payload"] = serde_json::json!(hex::encode(&body[2..]));
    }
    Some(v)
}

/// Name of a `feature_session` status. A manual workout writes 0 then 2,
/// REAL_STEPS writes 1 when enabled, daytime HR pairs 1 with 3, and SpO2 and resting HR end
/// with 8, 9 and 11. The other names are not confirmed.
pub fn session_status_name(status: u8) -> Option<&'static str> {
    Some(match status {
        0 => "start_by_user",
        1 => "start_by_system",
        2 => "end_user_request",
        3 => "end_normal_period",
        4 => "end_too_much_movement",
        5 => "end_low_battery",
        6 => "end_firmware_update",
        7 => "end_unexpected_error",
        8 => "end_ring_charging",
        9 => "end_resting_hr_detection",
        10 => "end_no_movement",
        11 => "end_ring_not_in_finger",
        12 => "start_by_ring_awhr_feature",
        _ => return None,
    })
}

/// Identify a BLE/radio-telemetry or diagnostic event whose payload layout is
/// device-internal: tag the event by name and preserve the raw body (plus the
/// leading sub-type byte, which these events use as a discriminator).
fn decode_telemetry(body: &[u8], kind: &str) -> Option<serde_json::Value> {
    if body.is_empty() {
        return None;
    }
    Some(serde_json::json!({
        "kind": kind,
        "subtype": body[0],
        "raw": hex::encode(body),
    }))
}

// ───────────────────────────────────────────────────────────────────────────
// UNVALIDATED decoders — layouts ported from the native parser (libringeventparser
// .so) but not yet confirmed against captured bytes, because these event types
// have not appeared in our syncs. Field names/units are inferred from the
// decompiled arithmetic (often only raw copies, so names are structural). Each
// result carries `"_status":"unvalidated"`. To validate: trigger the event
// (e.g. a walk for real_steps, the charger for battery), capture, then confirm
// the field mapping and remove the marker. See docs/algorithms/unvalidated-events.md.
// ───────────────────────────────────────────────────────────────────────────

fn le16(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn le32(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// `sleep_summary_1` (tag `0x49`): two minute-offsets from the event's ring time
/// to the sleep window start/end. The absolute timestamps need the event header
/// (unavailable here), so we surface the raw offsets.
fn decode_sleep_summary_1(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 4 {
        return None;
    }
    Some(serde_json::json!({
        "start_offset_min": le16(body, 0),
        "end_offset_min": le16(body, 2),
        "_status": "unvalidated",
    }))
}

/// `sleep_summary_2` (tag `0x4c`): 14-byte record (u64, u16, u32). Field
/// names/units unresolved in the decompile.
fn decode_sleep_summary_2(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() != 14 {
        return None;
    }
    Some(serde_json::json!({
        "field_a_u64": u64::from_le_bytes(body[0..8].try_into().unwrap()),
        "field_b_u16": le16(body, 8),
        "field_c_u32": le32(body, 10),
        "_status": "unvalidated",
    }))
}

/// `sleep_summary_3` (tag `0x4f`): 11-byte record; three fields are `>>3`
/// (÷8 fixed-point) in the parser.
fn decode_sleep_summary_3(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() != 11 {
        return None;
    }
    Some(serde_json::json!({
        "field_a": body[0] >> 3,
        "field_b": body[1] >> 3,
        "field_c": (le16(body, 2) >> 3) as u8,
        "field_d_u32": le32(body, 4),
        "field_e_u16": le16(body, 8),
        "field_f_u8": body[10],
        "_status": "unvalidated",
    }))
}

/// `sleep_summary_4` (tag `0x58`): 7-byte record (u32, u16, u8).
fn decode_sleep_summary_4(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() != 7 {
        return None;
    }
    Some(serde_json::json!({
        "field_a_u32": le32(body, 0),
        "field_b_u16": le16(body, 4),
        "field_c_u8": body[6],
        "_status": "unvalidated",
    }))
}

/// `real_steps_features_1/2` (tags `0x7e`/`0x7f`): 14-byte bit-packed gait-feature
/// halves. The byte layout below is confirmed against the native parser
/// (`EventParser::parse_api_real_steps_features_1` in libringeventparser.so). A full
/// gait window needs BOTH events combined into 27 quantized columns (feature_2's last
/// byte supplies the 9th/carry bits of the `<<1` fields), then run through
/// `steps_motion_decoder`. The pairing is [`pair_real_steps`] / [`unpack_real_steps`];
/// this per-event decoder surfaces part-1's raw fields only.
fn decode_real_steps(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() != 14 {
        return None;
    }
    let p = body;
    let fields = [
        ((p[3] >> 7) as u16) | ((p[0] as u16) << 1),
        (p[1] as u16) << 1,
        (p[2] as u16) << 1,
        (p[3] & 0x7f) as u16,
        p[4] as u16,
        p[5] as u16,
        p[6] as u16,
        p[7] as u16,
        ((p[11] >> 7) as u16) | ((p[8] as u16) << 1),
        (p[9] as u16) << 1,
        (p[10] as u16) << 1,
        (p[11] & 0x7f) as u16,
        p[12] as u16,
        p[13] as u16,
    ];
    Some(serde_json::json!({ "fields": fields, "_status": "part1_raw" }))
}

/// Part 2 of a gait record (tag `0x7f`): the second 14-byte half of a gait record.
/// Fields are the raw values before the carry bits of `carry_byte` (`body[13]`) are
/// merged; [`unpack_real_steps`] does the merge and orders all 27 columns. Every merged
/// column stays inside its bit width, and the part-2 timestamp is the part-1 timestamp plus 1.
fn decode_real_steps_part2(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() != 14 {
        return None;
    }
    let p = body;
    let fields = [
        p[0] as u16,
        p[1] as u16,
        ((p[5] >> 7) as u16) | ((p[2] as u16) << 1),
        (p[3] as u16) << 1,
        (p[4] as u16) << 1,
        (p[5] & 0x7f) as u16,
        p[6] as u16,
        p[7] as u16,
        p[8] as u16,
        p[9] as u16,
        (p[10] as u16) << 2,
        p[11] as u16,
        p[12] as u16,
    ];
    Some(serde_json::json!({ "fields": fields, "carry_byte": p[13], "_status": "part2_raw" }))
}

/// Number of quantized columns in one gait record (`steps_motion_decoder` input).
pub const REAL_STEPS_COLUMNS: usize = 27;

/// One gait record: the 27 columns built from a `0x7e` event and the `0x7f` event
/// stamped one decisecond later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RealStepRecord {
    /// Timestamp (deciseconds) of the `0x7e` event.
    pub timestamp: u32,
    pub columns: [u16; REAL_STEPS_COLUMNS],
}

/// Combine the 14-byte bodies of `0x7e` (`part1`) and `0x7f` (`part2`) into the 27
/// columns `steps_motion_decoder` takes: three globals, then three blocks
/// of eight. `part2[13]` carries the ninth bit of six `<<1` fields and the low two
/// bits of the first global. Same arithmetic as `unpack27` in
/// `tools/run_activity_model.py`.
pub fn unpack_real_steps(part1: &[u8], part2: &[u8]) -> Option<[u16; REAL_STEPS_COLUMNS]> {
    if part1.len() != 14 || part2.len() != 14 {
        return None;
    }
    let (p1, p2) = (part1, part2);
    let c = p2[13] as u16;
    let w = |x: u8| x as u16;
    Some([
        (w(p2[10]) << 2) | (c & 0x3),
        w(p2[11]),
        w(p2[12]),
        (w(p1[0]) << 1) | w(p1[3] >> 7),
        (w(p1[1]) << 1) | ((c >> 7) & 1),
        (w(p1[2]) << 1) | ((c >> 6) & 1),
        w(p1[3] & 0x7f),
        w(p1[4]),
        w(p1[5]),
        w(p1[6]),
        w(p1[7]),
        (w(p1[8]) << 1) | w(p1[11] >> 7),
        (w(p1[9]) << 1) | ((c >> 5) & 1),
        (w(p1[10]) << 1) | ((c >> 4) & 1),
        w(p1[11] & 0x7f),
        w(p1[12]),
        w(p1[13]),
        w(p2[0]),
        w(p2[1]),
        (w(p2[2]) << 1) | w(p2[5] >> 7),
        (w(p2[3]) << 1) | ((c >> 3) & 1),
        (w(p2[4]) << 1) | ((c >> 2) & 1),
        w(p2[5] & 0x7f),
        w(p2[6]),
        w(p2[7]),
        w(p2[8]),
        w(p2[9]),
    ])
}

/// Pair `(tag, timestamp, body)` triples of `0x7e` and `0x7f` events into gait
/// records, in `0x7e` order. A `0x7e` without a `0x7f` at `timestamp + 1` is dropped.
pub fn pair_real_steps<'a, I>(events: I) -> Vec<RealStepRecord>
where
    I: IntoIterator<Item = (u8, u32, &'a [u8])>,
{
    let mut first = Vec::new();
    let mut second = std::collections::HashMap::new();
    for (tag, ts, body) in events {
        match tag {
            0x7e => first.push((ts, body)),
            0x7f => {
                second.insert(ts, body);
            }
            _ => {}
        }
    }
    first
        .into_iter()
        .filter_map(|(ts, p1)| {
            let p2 = second.get(&ts.wrapping_add(1))?;
            Some(RealStepRecord {
                timestamp: ts,
                columns: unpack_real_steps(p1, p2)?,
            })
        })
        .collect()
}

/// `ehr_trace_event` (tag `0x73`), written during exercise heart rate (feature 0x03).
/// Layout (inferred):
/// `counter` (u8, +1 per event), `trace_type` (u8,
/// 0 or 1), then `(freq1, freq2, pov_x10)` byte triples, as many as fit (4 in a
/// 14-byte event, 1 in a 5-byte event). Events come in groups of four every 12 s:
/// two of type 0 then two of type 1, so each trace holds five triples split 4 + 1,
/// sorted by decreasing `pov_x10`. Type 0 is taken to be ACM (motion
/// spectrum) and type 1 PPG. Frequency units are not confirmed; the values (50 to
/// 195) fit beats or cycles per minute.
fn decode_ehr_trace(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 5 || !(body.len() - 2).is_multiple_of(3) {
        return None;
    }
    let peaks: Vec<serde_json::Value> = body[2..]
        .chunks_exact(3)
        .map(|t| serde_json::json!({ "freq1": t[0], "freq2": t[1], "pov_x10": t[2] }))
        .collect();
    let trace = match body[1] {
        0 => "acm",
        1 => "ppg",
        _ => "unknown",
    };
    Some(serde_json::json!({
        "counter": body[0],
        "trace_type": body[1],
        "trace": trace,
        "peaks": peaks,
        "_status": "inferred",
    }))
}

/// `aohr_event` (tag `0x86`): always-on HR. Header flag, a base offset, then a
/// count and `count` 2-byte samples `(value, status)` at a fixed 1920 ms interval.
fn decode_aohr(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() < 3 {
        return None;
    }
    let count = body[2] as usize;
    if body.len() != count * 2 + 3 {
        return None;
    }
    // Field names per the AohrEvent protobuf: per-sample (bpm, quality).
    let bpm: Vec<u8> = (0..count).map(|i| body[3 + 2 * i]).collect();
    let quality: Vec<u8> = (0..count).map(|i| body[4 + 2 * i]).collect();
    Some(serde_json::json!({
        "flag": body[0] & 1,
        "base_offset": body[1],
        "interval_ms": 1920,
        "bpm": bpm,
        "quality": quality,
        "_status": "unvalidated",
    }))
}

/// `ambient_event` (tag `0x84`): signed-16 samples at a 5-minute interval.
fn decode_ambient(body: &[u8]) -> Option<serde_json::Value> {
    if body.is_empty() || !body.len().is_multiple_of(2) {
        return None;
    }
    let values: Vec<i16> = (0..body.len() / 2)
        .map(|i| le16(body, 2 * i) as i16)
        .collect();
    Some(serde_json::json!({
        "values": values,
        "interval_min": 5,
        "_status": "unvalidated",
    }))
}

/// `atlas_metadata` (tag `0x87`): control message that opens an Atlas (bioZ)
/// stream. Only the subtype-0 "start" form (10 bytes) is decoded.
fn decode_atlas_metadata(body: &[u8]) -> Option<serde_json::Value> {
    if body.len() != 10 || body[0] != 0 {
        return None;
    }
    Some(serde_json::json!({
        "subtype": body[0],
        "sensor_type": body[1],
        "cfg_a": body[3],
        "cfg_b": body[4],
        "channel_count": body[5],
        "cfg_word": le32(body, 6),
        "_status": "unvalidated",
    }))
}

/// `atlas_raw_bioz_data` (tag `0x88`): delta-coded i32 sample stream. Each byte is
/// a signed-8 delta added to a running value; a `0x80` byte escapes into a 3-byte
/// 24-bit little-endian absolute sample (sign-extended).
fn decode_atlas_raw_bioz(body: &[u8]) -> Option<serde_json::Value> {
    if body.is_empty() {
        return None;
    }
    let mut samples: Vec<i32> = Vec::new();
    let mut run: i32 = 0;
    let mut mode_abs = false;
    let mut acc: u32 = 0;
    let mut k = 0u32;
    for &b in body {
        if !mode_abs {
            if b == 0x80 {
                mode_abs = true;
                acc = 0;
                k = 0;
            } else {
                run = run.wrapping_add(b as i8 as i32);
                samples.push(run);
            }
        } else {
            acc |= (b as u32) << (k * 8);
            k += 1;
            if k == 3 {
                if acc & 0x80_0000 != 0 {
                    acc |= 0xff00_0000;
                }
                run = acc as i32;
                samples.push(run);
                mode_abs = false;
            }
        }
    }
    Some(serde_json::json!({ "samples": samples, "_status": "unvalidated" }))
}

/// `debug_data` subtype `0x24`: `[0x24, pct, mV (u16 le), flags]`. Bit 1 of `flags` is
/// `charging`, bit 0 is `in_charger`; bits 2..7 were 0 in all 278 captured events. The
/// four-byte form has no flags byte. A ring seated on the charger reports `charging`
/// until full, then `in_charger` alone (100 %). Bit assignment: 5 events with one bit set (docs/algorithms/metrics.md).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BatteryLevelChanged {
    pub battery_pct: u8,
    pub voltage_mv: u16,
    pub charging: Option<bool>,
    pub in_charger: Option<bool>,
}

impl BatteryLevelChanged {
    /// Parse a `debug_data` body including the subtype byte.
    pub fn parse(body: &[u8]) -> Option<Self> {
        if body.len() < 4 || body[0] != 0x24 {
            return None;
        }
        let flags = body.get(4).copied();
        Some(Self {
            battery_pct: body[1],
            voltage_mv: le16(body, 2),
            charging: flags.map(|f| f & 0b10 != 0),
            in_charger: flags.map(|f| f & 0b01 != 0),
        })
    }
}

/// Name of a `debug_data` subtype (first body byte), from the dispatch table of the native
/// `parse_api_debug_data`. Ids the table rejects (3 to 6, 8, 0x0b, 0x13, 0x16, 0x2f, 0x30,
/// 0x39, 0x3b, 0x40 to 0x49 and above 0x4a) return `None`.
pub fn debug_subtype_name(subtype: u8) -> Option<&'static str> {
    Some(match subtype {
        0x02 => "hr_settings_data",
        0x07 => "coredump",
        0x09 => "sleep_statistics",
        0x0a => "flash_usage_statistics",
        0x0c => "period_info_statistics",
        0x0d => "ble_usage_statistics",
        0x0e => "ble_mode_switch",
        0x0f => "security_failure",
        0x10 => "background_dfu_state",
        0x11 => "charging_time",
        0x12 => "raw_data_dump",
        0x14 => "fuel_gauge_statistics",
        0x15 => "finger_detection",
        0x17 => "ble_module_error",
        0x18 => "ble_pairing_completed",
        0x19 => "bond_information_removed",
        0x1a => "event_sync_statistics",
        0x1b => "bootloader_debug_log",
        0x1c => "crash_dump",
        0x1d => "crash_dump_event_queue",
        0x1e => "fuel_gauge_register_dump",
        0x1f => "ring_hw_information",
        0x20 => "charging_ended_statistics",
        0x21 => "fuel_gauge_logging_registers",
        0x22 => "buffer_wrapped",
        0x23 => "event_sync_cache_statistics",
        0x24 => "battery_level_changed",
        0x25 => "hardware_test_start_values",
        0x26 => "hardware_test_result_values",
        0x27 => "charging_ended_statistics_continued",
        0x28 => "afe_statistics_values",
        0x29 => "acm_configuration_change",
        0x2a => "field_test_information",
        0x2b => "stack_usage_statistics",
        0x2c => "field_test_mcu_pin_config_info",
        0x2d => "hardware_test_pin_adc_check_data",
        0x2e => "hardware_test_adjacent_pin_adc_check_data",
        0x31 => "hardware_ring_rotation_index_contributor",
        0x32 => "hardware_test_battery_dcir_test_data_1",
        0x34 => "hardware_test_battery_dcir_test_data_2",
        0x33 => "open_afe_ppg_settings_data",
        0x35 => "ppg_signal_quality_stats",
        0x36 => "charger_information",
        0x37 => "raw_ring_battery_voltage",
        0x38 => "data_reliability_index",
        0x3a => "hardware_test_external_clock_measurement_data",
        0x3c => "event_statistics_data",
        0x3d => "charger_debug_information",
        0x3e => "low_battery_notification_trigger",
        0x3f => "daily_drop_sample",
        0x4a => "fuel_gauge_capacity_delta_statistics",
        _ => return None,
    })
}

fn is_printable(b: &[u8]) -> bool {
    b.iter().all(|&b| b == 0 || (0x20..0x7f).contains(&b))
}

/// `debug_data` (tag `0x61`): a subtype byte then a subtype-specific record. The native
/// `parse_api_debug_data` always dispatches on the subtype, so a body whose subtype is in
/// [`debug_subtype_name`] is binary even when every byte is printable (for example
/// `24 20 00 00 00`, battery 32 %, 0 mV). Subtypes without a decoder here keep the raw body
/// under their native name. Subtype `0x04` is printable text after the subtype byte
/// (`brx;p;47;65`, `Tsf;<unix>`) that the native table rejects. Other bodies are ASCII when
/// printable and raw otherwise.
fn decode_debug_data(body: &[u8]) -> Option<serde_json::Value> {
    if body.is_empty() {
        return None;
    }
    if body[0] == 0x04 && body.len() > 1 && is_printable(&body[1..]) {
        return decode_ascii(&body[1..]).map(|mut v| {
            v["kind"] = serde_json::json!("debug_text");
            v["subtype"] = serde_json::json!(4);
            v
        });
    }
    if let Some(name) = debug_subtype_name(body[0]) {
        let sub = body[0];
        match sub {
            0x11 if body.len() >= 5 => {
                return Some(serde_json::json!({
                    "kind": "charging_time", "subtype": 0x11,
                    "charging_time": le32(body, 1), "_status": "unvalidated",
                }));
            }
            0x24 => {
                if let Some(b) = BatteryLevelChanged::parse(body) {
                    let mut v = serde_json::json!({
                        "kind": "battery_level_changed", "subtype": 0x24,
                        "battery_pct": b.battery_pct, "voltage_mv": b.voltage_mv,
                    });
                    if let (Some(c), Some(i)) = (b.charging, b.in_charger) {
                        v["charging"] = serde_json::json!(c);
                        v["in_charger"] = serde_json::json!(i);
                    }
                    return Some(v);
                }
            }
            _ => {
                if let Some(v) = crate::debug_data::decode(body) {
                    return Some(v);
                }
            }
        }
        return Some(serde_json::json!({
            "kind": "debug_data", "subtype": sub, "name": name,
            "raw": hex::encode(body), "_status": "unvalidated",
        }));
    }
    if is_printable(body) {
        return decode_ascii(body);
    }
    Some(serde_json::json!({
        "kind": "debug_data", "subtype": body[0],
        "raw": hex::encode(body), "_status": "unvalidated",
    }))
}

pub fn event_name(tag: u8) -> &'static str {
    match tag {
        0x41 => "ring_start",
        0x42 => "time_sync",
        0x43 => "debug_event",
        0x44 => "ibi_event",
        0x45 => "state_change",
        0x46 => "temp_event",
        0x47 => "motion_event",
        0x48 => "sleep_period_information",
        0x49 => "sleep_summary_1",
        0x4a => "ppg_amplitude",
        0x4b => "sleep_phase_information",
        0x4c => "sleep_summary_2",
        0x4d => "ring_sleep_feature_information",
        0x4e => "sleep_phase_details",
        0x4f => "sleep_summary_3",
        0x50 => "activity_information",
        0x51 => "activity_summary_1",
        0x52 => "activity_summary_2",
        0x53 => "wear_event",
        0x54 => "recovery_summary",
        0x55 => "sleep_heart_rate",
        0x56 => "alert_event",
        0x57 => "ring_sleep_feature_information_2",
        0x58 => "sleep_summary_4",
        0x59 => "eda_event",
        0x5a => "sleep_phase_data",
        0x5b => "ble_connection",
        0x5c => "user_information",
        0x5d => "hrv_event",
        0x5e => "self_test_event",
        0x5f => "raw_acm_event",
        0x60 => "ibi_and_amplitude_event",
        0x61 => "debug_data",
        0x62 => "on_demand_meas",
        0x63 => "ppg_peak_event",
        0x64 => "raw_ppg_event",
        0x65 => "on_demand_session",
        0x66 => "on_demand_motion",
        0x67 => "raw_ppg_summary",
        0x68 => "raw_ppg_data",
        0x69 => "temp_period",
        0x6a => "sleep_period_information_2",
        0x6b => "motion_period",
        0x6c => "feature_session",
        0x6d => "meas_quality_event",
        0x6e => "spo2_ibi_and_amplitude_event",
        0x6f => "spo2_event",
        0x70 => "spo2_smoothed_event",
        0x71 => "green_ibi_and_amplitude_event",
        0x72 => "sleep_acm_period",
        0x73 => "ehr_trace_event",
        0x74 => "ehr_acm_intensity_event",
        0x75 => "sleep_temp_event",
        0x76 => "bedtime_period",
        0x77 => "spo2_dc_event",
        0x79 => "self_test_data_event",
        0x7a => "tag_event",
        0x7e => "real_step_event_feature_1",
        0x7f => "real_step_event_feature_2",
        0x80 => "green_ibi_quality_event",
        0x81 => "cva_raw_ppg_data",
        0x8b => "spo2_r_pi_event",
        0x82 => "scan_start",
        0x83 => "scan_end",
        0x85 => "rtc_beacon",
        _ => "unknown",
    }
}

/// Summary frame returned at the end of a `GetEvent` batch (tag `0x11`).
#[derive(Clone, Copy, Debug)]
pub struct EventBatchSummary {
    pub events_received: u8,
    pub sleep_analysis_progress: u8,
    pub bytes_left: u32,
}

impl EventBatchSummary {
    pub fn parse(packet: &Packet) -> Option<EventBatchSummary> {
        if packet.tag != 0x11 || packet.payload.len() < 6 {
            return None;
        }
        let p = &packet.payload;
        Some(EventBatchSummary {
            events_received: p[0],
            sleep_analysis_progress: p[1],
            bytes_left: u32::from_le_bytes([p[2], p[3], p[4], p[5]]),
        })
    }
}

/// Extended `ExtGetEvent` confirmation (`0x2f` ext `0x42`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExtEventBatchSummary {
    pub events_received: u16,
    pub sleep_analysis_progress: u8,
    pub bytes_left: u32,
    pub buffer_id: u8,
    pub result_code: u8,
}

impl ExtEventBatchSummary {
    pub fn parse(packet: &Packet) -> Option<ExtEventBatchSummary> {
        if packet.tag != 0x2f || packet.payload.first().copied() != Some(0x42) {
            return None;
        }
        let p = &packet.payload[1..];
        if p.len() < 9 {
            return None;
        }
        Some(ExtEventBatchSummary {
            events_received: u16::from_le_bytes([p[0], p[1]]),
            sleep_analysis_progress: p[2],
            bytes_left: u32::from_le_bytes([p[3], p[4], p[5], p[6]]),
            buffer_id: p[7],
            result_code: p[8],
        })
    }
}

/// Reassembles `ExtGetEvent` envelope chunks (`0x2f` ext `0x43`) into normal
/// history-event packets.
///
/// Android accumulates each `0x43` chunk into length-prefixed envelopes. Each
/// completed envelope contains bundled events encoded as
/// `control | tag | ext_len | timestamp_varint | body`. The body bytes are the
/// same bytes returned by legacy `GetEvent`; the timestamp is absolute
/// milliseconds for the first bundled event and then millisecond deltas.
#[derive(Default, Debug)]
pub struct ExtEventEnvelopeParser {
    len_buf: Vec<u8>,
    expected: Option<usize>,
    payload: Vec<u8>,
}

impl ExtEventEnvelopeParser {
    pub fn push_packet(&mut self, packet: &Packet) -> Vec<Packet> {
        if packet.tag != 0x2f || packet.payload.first().copied() != Some(0x43) {
            return Vec::new();
        }

        let mut out = Vec::new();
        let mut data = &packet.payload[1..];
        while !data.is_empty() {
            if self.expected.is_none() {
                let need = 2usize.saturating_sub(self.len_buf.len());
                let take = need.min(data.len());
                self.len_buf.extend_from_slice(&data[..take]);
                data = &data[take..];
                if self.len_buf.len() < 2 {
                    continue;
                }
                let len = u16::from_le_bytes([self.len_buf[0], self.len_buf[1]]) as usize;
                self.len_buf.clear();
                self.expected = Some(len);
                self.payload.clear();
                if len == 0 {
                    self.expected = None;
                }
            }

            if let Some(expected) = self.expected {
                let need = expected.saturating_sub(self.payload.len());
                let take = need.min(data.len());
                self.payload.extend_from_slice(&data[..take]);
                data = &data[take..];
                if self.payload.len() == expected {
                    out.extend(self.parse_bundle());
                    self.payload.clear();
                    self.expected = None;
                }
            }
        }
        out
    }

    fn parse_bundle(&mut self) -> Vec<Packet> {
        let mut out = Vec::new();
        let mut i = 0usize;
        let mut last_ms: Option<u64> = None;
        let mut last_timestamp: Option<u32> = None;
        while i + 3 <= self.payload.len() {
            let _control = self.payload[i];
            let tag = self.payload[i + 1];
            let ext_len = self.payload[i + 2] as usize;
            let start = i + 3;
            let end = start + ext_len;
            if tag < crate::protocol::HISTORY_EVENT_PREFIX || end > self.payload.len() {
                break;
            }

            let Some((encoded_ts, used)) = read_varint(&self.payload[start..end]) else {
                break;
            };
            let ms = match last_ms {
                Some(prev) if encoded_ts < 100_000_000 => prev.saturating_add(encoded_ts),
                _ => encoded_ts,
            };
            last_ms = Some(ms);

            let mut timestamp = (ms / 100) as u32;
            if let Some(prev_ts) = last_timestamp {
                if encoded_ts > 0 && timestamp <= prev_ts {
                    timestamp = prev_ts.saturating_add(1);
                }
            }
            last_timestamp = Some(timestamp);

            let mut payload = Vec::with_capacity(4 + end.saturating_sub(start + used));
            payload.extend_from_slice(&timestamp.to_le_bytes());
            payload.extend_from_slice(&self.payload[start + used..end]);
            out.push(Packet::new(tag, payload));
            i = end;
        }
        out
    }
}

fn read_varint(data: &[u8]) -> Option<(u64, usize)> {
    let mut value = 0u64;
    for (i, b) in data.iter().copied().take(10).enumerate() {
        value |= ((b & 0x7f) as u64) << (7 * i);
        if b & 0x80 == 0 {
            return Some((value, i + 1));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aohr_unvalidated_shape() {
        // count=6 -> len = 6*2+3 = 15; values at even, status at odd
        let mut b = vec![0x01u8, 0x00, 0x06];
        for i in 0..6u8 {
            b.push(50 + i);
            b.push(1);
        }
        let v = decode_aohr(&b).unwrap();
        assert_eq!(v["bpm"].as_array().unwrap().len(), 6);
        assert_eq!(v["quality"].as_array().unwrap().len(), 6);
        assert_eq!(v["interval_ms"], 1920);
        assert_eq!(v["_status"], "unvalidated");
    }

    #[test]
    fn ambient_signed_samples() {
        let v = decode_ambient(&[0x10, 0x00, 0xff, 0xff]).unwrap();
        assert_eq!(v["values"], serde_json::json!([16, -1]));
    }

    #[test]
    fn atlas_bioz_delta_and_escape() {
        // +5, +5, escape -> 24-bit absolute 100
        let v = decode_atlas_raw_bioz(&[5, 5, 0x80, 0x64, 0x00, 0x00]).unwrap();
        assert_eq!(v["samples"], serde_json::json!([5, 10, 100]));
    }

    #[test]
    fn debug_data_battery_subtype() {
        // non-printable body -> binary path; subtype 0x24 battery, level 95, mV 4200
        let v = decode_debug_data(&[0x24, 95, 0x68, 0x10]).unwrap();
        assert_eq!(v["kind"], "battery_level_changed");
        assert_eq!(v["battery_pct"], 95);
        assert_eq!(v["voltage_mv"], 4200);
        assert!(v.get("charging").is_none());
    }

    #[test]
    fn battery_level_changed_charge_flags() {
        // (flags, charging, in_charger): off charger, contact, charging, full and seated
        for (flags, charging, in_charger) in
            [(0u8, false, false), (2, true, false), (3, true, true), (1, false, true)]
        {
            let b = BatteryLevelChanged::parse(&[0x24, 90, 0x68, 0x10, flags]).unwrap();
            assert_eq!((b.charging, b.in_charger), (Some(charging), Some(in_charger)));
            let v = decode_debug_data(&[0x24, 90, 0x68, 0x10, flags]).unwrap();
            assert_eq!(v["charging"], charging);
            assert_eq!(v["in_charger"], in_charger);
        }
        assert!(BatteryLevelChanged::parse(&[0x11, 90, 0x68, 0x10, 3]).is_none());
        assert!(BatteryLevelChanged::parse(&[0x24, 90, 0x68]).is_none());
    }

    #[test]
    fn debug_data_dispatches_on_subtype_before_ascii() {
        // every byte printable, but subtype 0x24 is binary: battery 32 %, 0 mV, no flags
        let v = decode_debug_data(&[0x24, 0x20, 0, 0, 0]).unwrap();
        assert_eq!(v["kind"], "battery_level_changed");
        assert_eq!(v["battery_pct"], 32);
        assert_eq!(v["charging"], false);
        // known subtype without a decoder keeps its raw body under the native name
        let v = decode_debug_data(&[0x28, 1, 2, 3]).unwrap();
        assert_eq!(v["name"], "afe_statistics_values");
        assert_eq!(v["raw"], "28010203");
        // subtype 0x04 is text after the subtype byte
        let v = decode_debug_data(b"\x04brx;p;47;65").unwrap();
        assert_eq!(v["kind"], "debug_text");
        assert_eq!(v["ascii"], "brx;p;47;65");
        // ids the native table rejects stay raw
        assert!(debug_subtype_name(0x3b).is_none());
        assert_ne!(debug_subtype_name(0x32), debug_subtype_name(0x34));
    }

    #[test]
    fn debug_data_ascii_still_works() {
        let v = decode_debug_data(b"git;ca22327").unwrap();
        assert_eq!(v["ascii"], "git;ca22327");
    }

    #[test]
    fn decodes_feature_session() {
        // captured 0x6c body: feature 2, status 1, value 5
        let v = decode_feature_session(&[0x02, 0x01, 0x05, 0x00]).unwrap();
        assert_eq!(v["feature_id"], 2);
        assert_eq!(v["session_status"], 1);
        assert_eq!(v["value"], 5);
    }

    #[test]
    fn decodes_feature_session_workout_and_steps() {
        // REAL_STEPS start by system, manual workout start by user and end by user
        // request (feature 3 carries 5 payload bytes).
        let v = decode_feature_session(&hex::decode("0B0100").unwrap()).unwrap();
        assert_eq!(v["feature_id"], 11);
        assert_eq!(v["status_name"], "start_by_system");
        assert_eq!(v["payload"], "00");
        assert!(v.get("value").is_none());
        let v = decode_feature_session(&hex::decode("03000300000000").unwrap()).unwrap();
        assert_eq!(v["session_status"], 0);
        assert_eq!(v["status_name"], "start_by_user");
        assert_eq!(v["value"], 3);
        let v = decode_feature_session(&hex::decode("03020300000000").unwrap()).unwrap();
        assert_eq!(v["status_name"], "end_user_request");
        assert_eq!(session_status_name(99), None);
    }

    #[test]
    fn unpacks_real_steps_pair() {
        // Record pair, 0x7e then 0x7f one tick later (block 3 has zero fields, as when
        // no step is detected).
        let p1 = hex::decode("644B5A9E3C142D4669507D8C2133").unwrap();
        let p2 = hex::decode("1219963246B70800406396285A56").unwrap();
        let cols = unpack_real_steps(&p1, &p2).unwrap();
        assert_eq!(
            cols,
            [
                602, 40, 90, 201, 150, 181, 30, 60, 20, 45, 70, 211, 160, 251, 12, 33, 51, 18,
                25, 301, 100, 141, 55, 8, 0, 64, 99
            ]
        );
        // block 1 of another record has two zero fields
        let p1 = hex::decode("5F00002F4200A348662673950528").unwrap();
        let p2 = hex::decode("090E82009B1103587806C30C2221").unwrap();
        let cols = unpack_real_steps(&p1, &p2).unwrap();
        assert_eq!(&cols[3..11], &[190, 0, 0, 47, 66, 0, 163, 72]);
        assert_eq!(cols[0], 781);
        assert!(unpack_real_steps(&p1[..13], &p2).is_none());
    }

    #[test]
    fn pairs_real_steps_by_timestamp() {
        let p1 = hex::decode("644B5A9E3C142D4669507D8C2133").unwrap();
        let p2 = hex::decode("1219963246B70800406396285A56").unwrap();
        let lone = hex::decode("B100001044006A3CB0D12D9C4B41").unwrap();
        let recs = pair_real_steps([
            (0x7e, 100u32, &p1[..]),
            (0x7f, 101, &p2[..]),
            (0x7e, 400, &lone[..]),
        ]);
        assert_eq!(recs.len(), 1);
        assert_eq!(recs[0].timestamp, 100);
        assert_eq!(recs[0].columns[0], 602);
    }

    #[test]
    fn real_steps_part2_fields() {
        let p2 = hex::decode("1219963246B70800406396285A56").unwrap();
        let v = decode_real_steps_part2(&p2).unwrap();
        assert_eq!(v["carry_byte"], 0x56);
        assert_eq!(v["fields"].as_array().unwrap().len(), 13);
        assert_eq!(v["fields"][10], 600);
        assert!(decode_real_steps_part2(&p2[..13]).is_none());
    }

    #[test]
    fn decodes_ehr_trace_group() {
        // One 12 s group: ACM 4 + 1 triples, then PPG 4 + 1 triples.
        let v = decode_ehr_trace(&hex::decode("0000585805464604343403646E02").unwrap()).unwrap();
        assert_eq!(v["counter"], 0);
        assert_eq!(v["trace"], "acm");
        assert_eq!(v["peaks"].as_array().unwrap().len(), 4);
        assert_eq!(
            v["peaks"][0],
            serde_json::json!({"freq1": 88, "freq2": 88, "pov_x10": 5})
        );
        let v = decode_ehr_trace(&hex::decode("0100A0A502").unwrap()).unwrap();
        assert_eq!(v["counter"], 1);
        assert_eq!(
            v["peaks"],
            serde_json::json!([{"freq1": 160, "freq2": 165, "pov_x10": 2}])
        );
        let v = decode_ehr_trace(&hex::decode("02013C42054B5004787D03505C01").unwrap()).unwrap();
        assert_eq!(v["trace"], "ppg");
        assert_eq!(
            v["peaks"][3],
            serde_json::json!({"freq1": 80, "freq2": 92, "pov_x10": 1})
        );
        assert!(decode_ehr_trace(&[0, 0, 1, 2]).is_none());
        // routed through the public entry point
        assert!(decode_event_body(0x73, &hex::decode("0301708002").unwrap()).is_some());
    }

    #[test]
    fn decodes_ehr_acm_intensity() {
        // A full event (7 u16 LE values) and a closing partial one.
        let v =
            decode_event_body(0x74, &hex::decode("0C000F0013001A001F0028002C00").unwrap()).unwrap();
        assert_eq!(
            v["intensity"],
            serde_json::json!([12, 15, 19, 26, 31, 40, 44])
        );
        let v = decode_event_body(0x74, &hex::decode("3C00340037003D00").unwrap()).unwrap();
        assert_eq!(v["intensity"], serde_json::json!([60, 52, 55, 61]));
    }

    #[test]
    fn decodes_motion_period() {
        // captured 0x6b body (14 B): header 0x30 -> type 0, last byte holds 3 levels
        let body = hex::decode("30abefaa596ea89669197afffffb").unwrap();
        let v = decode_motion_period(&body).unwrap();
        assert_eq!(v["period_type"], 0);
        // 12 full bytes at 4 levels each + final byte at 3 levels = 51 two-bit levels
        assert_eq!(v["motion_levels"].as_array().unwrap().len(), 51);
    }

    #[test]
    fn parses_batch_summary() {
        // 11 08 08 00 9e0e0000 0300 -> 8 events, 3742 bytes left
        let p = Packet::parse(&hex::decode("110808009e0e00000300").unwrap()).unwrap();
        let s = EventBatchSummary::parse(&p).unwrap();
        assert_eq!(s.events_received, 8);
        assert_eq!(s.bytes_left, 3742);
    }

    #[test]
    fn parses_ext_batch_summary() {
        // 2f 0a 42 events=8 sleep=3 bytes_left=3742 buffer=0 result=0
        let p = Packet::parse(&hex::decode("2f0a420800039e0e00000000").unwrap()).unwrap();
        let s = ExtEventBatchSummary::parse(&p).unwrap();
        assert_eq!(s.events_received, 8);
        assert_eq!(s.sleep_analysis_progress, 3);
        assert_eq!(s.bytes_left, 3742);
        assert_eq!(s.buffer_id, 0);
        assert_eq!(s.result_code, 0);
    }

    #[test]
    fn parses_split_ext_envelope() {
        let mut parser = ExtEventEnvelopeParser::default();
        // One split envelope containing one extended-bundled debug event:
        // control=0xaa, tag=0x43, ext_len=3, timestamp_ms=100, body=0xbb 0xcc.
        let p1 = Packet::parse(&hex::decode("2f04430600aa").unwrap()).unwrap();
        assert!(parser.push_packet(&p1).is_empty());
        let p2 = Packet::parse(&hex::decode("2f0643430364bbcc").unwrap()).unwrap();
        let out = parser.push_packet(&p2);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].tag, 0x43);
        let ev = RingEvent::from_packet(&out[0]);
        assert_eq!(ev.timestamp, 1);
        assert_eq!(ev.body, vec![0xbb, 0xcc]);
    }

    #[test]
    fn ext_envelope_timestamp_deltas_reset_per_envelope() {
        let mut parser = ExtEventEnvelopeParser::default();
        // Each completed envelope starts with an absolute millisecond timestamp,
        // even when that value is small after a ring reboot.
        let first = Packet::parse(&hex::decode("2f09430600aa430364bbcc").unwrap()).unwrap();
        let second = Packet::parse(&hex::decode("2f0a430700aa4304c801ddee").unwrap()).unwrap();

        let out1 = parser.push_packet(&first);
        let out2 = parser.push_packet(&second);

        assert_eq!(RingEvent::from_packet(&out1[0]).timestamp, 1);
        assert_eq!(RingEvent::from_packet(&out2[0]).timestamp, 2);
    }

    #[test]
    fn parses_real_ring5_ext_bundle_like_legacy() {
        let mut parser = ExtEventEnvelopeParser::default();
        let ext = Packet::parse(
            &hex::decode(concat!(
                "2fa343a000",
                "e57e13b4afb6c604ca0000d32c00a243b63b27ce5400",
                "217f0f01cc16b71956f3385f8533c75a5425",
                "5d4708bdbe013daf114d15",
                "f47e10e72eac9555133d255451a806516b3f00",
                "117f0f01a82ead954f9b3f59874fc8656449",
                "114608fd0bcf0bb80bdd0c",
                "d74709e1af013ab8054f1002",
                "9d7e10c22d8c1e30db572ac21bcb055f963c6c",
                "bf7f0f014755b44b5102544b4150cd5a6b24",
                "50470983bd013cd0ec600b01"
            ))
            .unwrap(),
        )
        .unwrap();
        let out = parser.push_packet(&ext);
        let got: Vec<String> = out.iter().map(|p| hex::encode(p.encode())).collect();
        let expected = [
            "7e123c60ba00ca0000d32c00a243b63b27ce5400",
            "7f123d60ba00cc16b71956f3385f8533c75a5425",
            "47093061ba003daf114d15",
            "7e126c61ba00ac9555133d255451a806516b3f00",
            "7f126d61ba00a82ead954f9b3f59874fc8656449",
            "460a7b61ba00cf0bb80bdd0c",
            "470a5c62ba003ab8054f1002",
            "7e129662ba008c1e30db572ac21bcb055f963c6c",
            "7f129762ba004755b44b5102544b4150cd5a6b24",
            "470a8863ba003cd0ec600b01",
        ];
        assert_eq!(got, expected);
    }

    #[test]
    fn decodes_debug_ascii() {
        // tag 0x43, 4-byte ts then ASCII "git;abc"
        let mut frame = vec![0x43, 0x0b, 0x01, 0x00, 0x00, 0x00];
        frame.extend_from_slice(b"git;abc");
        let p = Packet::parse(&frame).unwrap();
        let ev = RingEvent::from_packet(&p);
        assert_eq!(ev.name, "debug_event");
        assert_eq!(ev.decoded.unwrap()["ascii"], "git;abc");
    }

    #[test]
    fn decodes_temp_event_seven_probes() {
        // Captured temp_event body: 7x int16 LE centi-degrees.
        let body = hex::decode("1c0dec0b8d0aa90e1f0dae0c9c0c").unwrap();
        let v = decode_temperatures(&body).unwrap();
        let temps = v["temps_c"].as_array().unwrap();
        assert_eq!(temps.len(), 7);
        assert_eq!(temps[0].as_f64().unwrap(), 33.56);
        assert_eq!(temps[3].as_f64().unwrap(), 37.53);
    }

    #[test]
    fn decodes_temp_period_single() {
        // Captured temp_period body: one int16 LE centi-degree value.
        let v = decode_temperatures(&hex::decode("6c0d").unwrap()).unwrap();
        assert_eq!(v["temps_c"][0].as_f64().unwrap(), 34.36);
    }

    #[test]
    fn rejects_implausible_temperatures() {
        // Garbage out of sensor range stays raw (None) rather than mis-decoding.
        assert!(decode_temperatures(&[0xff, 0x7f]).is_none());
    }

    #[test]
    fn decodes_time_sync_timestamp() {
        // Captured time_sync body: u32 LE unix time then timezone bytes.
        let v = decode_time_sync(&hex::decode("4fd2376a0000000000").unwrap()).unwrap();
        assert_eq!(v["unix_time"].as_u64().unwrap(), 1_782_043_215);
        assert!(v.get("source").is_none());
    }

    #[test]
    fn decodes_synthetic_phone_time_sync_preserving_source() {
        let mut body = 1_787_733_221u32.to_le_bytes().to_vec();
        body.extend_from_slice(b"phone");
        let v = decode_time_sync(&body).unwrap();
        assert_eq!(v["unix_time"].as_u64().unwrap(), 1_787_733_221);
        assert_eq!(v["source"].as_str(), Some("phone"));
    }

    #[test]
    fn decodes_ring_start_real_bytes() {
        // Captured from a Ring 4 (ORE_06) on the boot that followed a factory
        // reset. The three version triplets match what `oura info` reported for
        // the same ring: firmware 2.12.3, bootloader 1.0.1, API 2.1.0.
        let v = decode_ring_start(&hex::decode("0400000032020c03010001020100").unwrap()).unwrap();
        assert_eq!(v["reason"].as_u64().unwrap(), 4);
        assert_eq!(v["unknown_byte_4"].as_u64().unwrap(), 0x32);
        assert_eq!(v["firmware_version"].as_str().unwrap(), "2.12.3");
        assert_eq!(v["bootloader_version"].as_str().unwrap(), "1.0.1");
        assert_eq!(v["api_version"].as_str().unwrap(), "2.1.0");
    }

    #[test]
    fn decodes_historical_audit_ring_start_bodies() {
        let samples = [
            (20715u32, "040000003A020103010001020100", 4u64, "2.1.3"),
            (7307868, "0400000038020103010001020100", 4, "2.1.3"),
            (21989329, "0400000038020103010001020100", 4, "2.1.3"),
            (30662842, "0400000038020103010001020100", 4, "2.1.3"),
            (34445201, "0400000038020114010001020100", 4, "2.1.20"),
            (40127511, "0130000038020114010001020100", 0x3001, "2.1.20"),
            (49912254, "0400000038020114010001020100", 4, "2.1.20"),
        ];
        for (_ts, hex_body, reason, fw) in samples {
            let body = hex::decode(hex_body).unwrap();
            let v = decode_event_body(0x41, &body).unwrap();
            assert_eq!(v["reason"].as_u64().unwrap(), reason);
            assert_eq!(v["firmware_version"].as_str().unwrap(), fw);
            assert_eq!(v["bootloader_version"].as_str().unwrap(), "1.0.1");
            assert_eq!(v["api_version"].as_str().unwrap(), "2.1.0");
        }
    }

    #[test]
    fn rejects_short_ring_start() {
        // A truncated body stays raw rather than decoding partial versions.
        assert!(decode_ring_start(&hex::decode("0400000032020c03").unwrap()).is_none());
    }

    #[test]
    fn decodes_user_information_defaults() {
        // Captured from a Ring 4 shortly after a factory reset: the sex byte is 2,
        // the "anything else" value bmr_schofield averages over, so these read as
        // firmware defaults rather than a configured profile.
        let v = decode_user_information(&hex::decode("284b02b0").unwrap()).unwrap();
        assert_eq!(v["age_years"].as_u64().unwrap(), 40);
        assert_eq!(v["weight_kg"].as_u64().unwrap(), 75);
        assert_eq!(v["sex_code"].as_u64().unwrap(), 2);
        assert_eq!(v["sex"].as_str().unwrap(), "unspecified");
        assert_eq!(v["height_cm"].as_u64().unwrap(), 176);
        assert_eq!(v["_status"].as_str().unwrap(), "inferred");
    }

    #[test]
    fn maps_user_information_sex_codes() {
        for (code, want) in [(0u8, "male"), (1, "female"), (2, "unspecified")] {
            let v = decode_user_information(&[30, 70, code, 170]).unwrap();
            assert_eq!(v["sex"].as_str().unwrap(), want);
        }
    }

    #[test]
    fn decodes_sleep_period_info() {
        // Synthetic 10-byte body exercising every field + scale from the native
        // parse_api_sleep_period_info. Replace with a captured 0x6a body once one
        // is available (see docs/native-decoder.md workflow).
        //   avg_hr 104*0.5=52 bpm, hr_trend -3*0.0625, mzci 16*0.0625,
        //   dzci 8*0.0625, breath 112/8=14, breath_v 100/8=12.5,
        //   motion_count 3, sleep_state 1, cv 0x8000/65536=0.5
        let body = [104u8, 0xFD, 16, 8, 112, 100, 3, 1, 0x00, 0x80];
        let v = decode_sleep_period_info(&body).unwrap();
        assert_eq!(v["average_hr"].as_f64().unwrap(), 52.0);
        assert_eq!(v["hr_trend"].as_f64().unwrap(), -0.1875);
        assert_eq!(v["mzci"].as_f64().unwrap(), 1.0);
        assert_eq!(v["dzci"].as_f64().unwrap(), 0.5);
        assert_eq!(v["breath"].as_f64().unwrap(), 14.0);
        assert_eq!(v["breath_v"].as_f64().unwrap(), 12.5);
        assert_eq!(v["motion_count"].as_u64().unwrap(), 3);
        assert_eq!(v["sleep_state"].as_i64().unwrap(), 1);
        assert_eq!(v["cv"].as_f64().unwrap(), 0.5);
        // Native range guards: motion_count >= 120 and sleep_state >= 3 are rejected.
        assert!(decode_sleep_period_info(&[104, 0, 0, 0, 0, 0, 120, 1, 0, 0]).is_none());
        assert!(decode_sleep_period_info(&[104, 0, 0, 0, 0, 0, 3, 3, 0, 0]).is_none());
        assert!(decode_sleep_period_info(&[0; 9]).is_none());
    }

    #[test]
    fn decodes_hrv_event() {
        // 3 samples: (hr=60,rmssd=40), (hr=62,rmssd=45), (hr=58,rmssd=50)
        let body = [60u8, 40, 62, 45, 58, 50];
        let v = decode_hrv(&body).unwrap();
        assert_eq!(v["hr_bpm"].as_array().unwrap().len(), 3);
        assert_eq!(v["hr_bpm"][1].as_u64().unwrap(), 62);
        assert_eq!(v["rmssd_ms"][2].as_u64().unwrap(), 50);
        assert_eq!(v["interval_min"].as_u64().unwrap(), 5);
    }

    #[test]
    fn decodes_green_ibi_quality_real_bytes() {
        // Captured Ring 5 0x80 body: resting beats ~47-50 bpm at quality 1.
        let body = hex::decode("9d09940b9d0d9a099a09a62e946e").unwrap();
        let v = decode_green_ibi_quality(&body).unwrap();
        let ibi = v["ibi_ms"].as_array().unwrap();
        assert_eq!(ibi.len(), 7);
        // first beat: (0x09 & 7) | (0x9d << 3) = 1 | 1256 = 1257 ms
        assert_eq!(ibi[0].as_u64().unwrap(), 1257);
        // good-quality beats yield plausible resting HR
        for hr in v["hr_bpm"].as_array().unwrap() {
            let h = hr.as_u64().unwrap();
            assert!((40..=60).contains(&h), "hr {h} out of resting range");
        }
    }

    #[test]
    fn decodes_activity_met() {
        // state=3, then bytes below/above 128
        let v = decode_activity_info(&[3, 10, 0x80, 0x90]).unwrap();
        assert_eq!(v["state"].as_u64().unwrap(), 3);
        let met = v["met"].as_array().unwrap();
        assert_eq!(met[0].as_f64().unwrap(), 1.0); // 10 * 0.1
        assert_eq!(met[1].as_f64().unwrap(), 12.8); // boundary
        assert_eq!(met[2].as_f64().unwrap(), 12.8 + 16.0 * 0.2); // 0x90-128=16
    }

    #[test]
    fn decodes_sleep_phases_codes() {
        // header byte, then one byte 0b00_01_10_11 = deep,light,rem,awake
        let v = decode_sleep_phases(&[0x00, 0b00_01_10_11]).unwrap();
        let p = v["phases"].as_array().unwrap();
        assert_eq!(p[0], "deep");
        assert_eq!(p[1], "light");
        assert_eq!(p[2], "rem");
        assert_eq!(p[3], "awake");
    }

    #[test]
    fn decodes_spo2_r_pi_real_bytes() {
        // Captured Ring 5 0x8b body: stable R-ratio ~0.78, plausible PI.
        let body = hex::decode("00321f8c323795328b9532bb95").unwrap();
        let v = decode_spo2_r_pi(&body).unwrap();
        let r = v["r"].as_array().unwrap();
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].as_f64().unwrap(), 0.783);
        for x in r {
            let rv = x.as_f64().unwrap();
            assert!(
                (0.5..1.0).contains(&rv),
                "R {rv} out of physiological range"
            );
        }
    }

    #[test]
    fn decodes_sleep_acm_period_real_bytes() {
        let body = hex::decode("b1004601f0001e003e000200").unwrap();
        let v = decode_sleep_acm_period(&body).unwrap();
        let m = v["acm_mad"].as_array().unwrap();
        assert_eq!(m.len(), 6);
        assert_eq!(m[0].as_f64().unwrap(), 0.6941); // 177/255
        assert_eq!(m[1].as_f64().unwrap(), 1.2745); // 1 + 70/255
    }

    #[test]
    fn decodes_bedtime_period_real_bytes() {
        // Captured after triggering sleep analysis: ~7.28 h window.
        let v = decode_bedtime_period(&hex::decode("74376100e6366500").unwrap()).unwrap();
        assert_eq!(v["bedtime_start_ds"].as_u64().unwrap(), 6_371_188);
        assert_eq!(v["bedtime_end_ds"].as_u64().unwrap(), 6_633_190);
        assert_eq!(v["duration_hours"].as_f64().unwrap(), 7.28);
    }

    #[test]
    fn decodes_motion_event() {
        // 0x6f,0x0c,0x1d,0x07,0x0c,0x07 -> orientation 3, axes signed ×8
        let v = decode_motion(&[0x6f, 0x0c, 0x1d, 0x07, 0x0c, 0x07]).unwrap();
        assert_eq!(v["orientation"].as_u64().unwrap(), 3);
        assert_eq!(v["avg_x"].as_i64().unwrap(), 12 * 8);
        assert_eq!(v["avg_y"].as_i64().unwrap(), 29 * 8);
        assert_eq!(v["avg_z"].as_i64().unwrap(), 7 * 8);
        assert_eq!(v["high_intensity"].as_u64().unwrap(), 7);
    }

    #[test]
    fn decodes_state_change_text() {
        // Captured state_change body: state byte 0x01 then ASCII "chg. stopped".
        let v = decode_state_text(&hex::decode("016368672e2073746f70706564").unwrap()).unwrap();
        assert_eq!(v["state"].as_u64().unwrap(), 1);
        assert_eq!(v["text"].as_str().unwrap(), "chg. stopped");
    }

    #[test]
    fn decodes_cva_raw_ppg() {
        // Captured cva_raw_ppg_data body: 0x80 + 24-bit absolute sample, then
        // signed i8 deltas.
        let v = decode_cva_raw_ppg(&hex::decode("8029c50702fefefefdfafbf7fd03").unwrap()).unwrap();
        assert_eq!(v["n"].as_u64().unwrap(), 11);
        assert_eq!(v["absolute_markers"].as_u64().unwrap(), 1);
        let s: Vec<i64> = v["ppg_samples"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_i64().unwrap())
            .collect();
        assert_eq!(&s[..4], &[509225, 509227, 509225, 509223]);
        assert_eq!(*s.last().unwrap(), 509198);
    }
}
