//! Decoders for the binary `debug_data` (tag `0x61`) subtypes, from the dispatch of the native
//! `parse_api_debug_data` and the `parse_*` function of each subtype (the event parser).
//!
//! Byte 0 of the body is the subtype, offsets below are body offsets, integers are
//! little-endian. Each decoder checks the native minimum length and returns `None` below it,
//! so a short body falls back to the raw record in `events::decode_debug_data`. A tick is
//! 1/32768 s. Layouts were checked against one ring and one firmware version unless a doc says
//! otherwise.
use serde_json::{json, Value};

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}
fn u24_at(b: &[u8], i: usize) -> u32 {
    b[i] as u32 | (b[i + 1] as u32) << 8 | (b[i + 2] as u32) << 16
}

/// Decode `body` (including the subtype byte) when its subtype has a decoder here.
pub fn decode(body: &[u8]) -> Option<Value> {
    let sub = *body.first()?;
    let (name, mut v) = match sub {
        0x09 => ("sleep_statistics", sleep_statistics(body)?),
        0x0a => ("flash_usage_statistics", flash_usage(body)?),
        0x0c => ("period_info_statistics", period_info(body)?),
        0x0d => ("ble_usage_statistics", ble_usage(body)?),
        0x14 => ("fuel_gauge_statistics", fuel_gauge_statistics(body)?),
        0x15 => ("finger_detection", finger_detection(body)?),
        0x18 => ("ble_pairing_completed", ble_pairing_completed(body)?),
        0x19 => ("bond_information_removed", bond_information_removed(body)?),
        0x1a => ("event_sync_statistics", event_sync_statistics(body)?),
        0x1e => ("fuel_gauge_register_dump", fuel_gauge_register_dump(body)?),
        0x1f => ("ring_hw_information", ring_hw_information(body)?),
        0x20 => ("charging_ended_statistics", charging_ended(body)?),
        0x21 => (
            "fuel_gauge_logging_registers",
            fuel_gauge_logging_registers(body)?,
        ),
        0x23 => ("event_sync_cache_statistics", event_sync_cache(body)?),
        0x27 => (
            "charging_ended_statistics_continued",
            charging_ended_continued(body)?,
        ),
        0x22 => ("buffer_wrapped", buffer_wrapped(body)?),
        0x25 => ("hardware_test_start_values", hardware_test_start(body)?),
        0x26 => (
            "hardware_test_result_values",
            hardware_test_result_part(body)?,
        ),
        0x28 => ("afe_statistics_values", afe_statistics(body)?),
        0x2a => ("field_test_information", field_test_information(body)?),
        0x2d => ("hardware_test_pin_adc_check_data", pin_adc_check(body)?),
        0x2e => (
            "hardware_test_adjacent_pin_adc_check_data",
            adjacent_pin_adc_check(body)?,
        ),
        0x32 => ("hardware_test_battery_dcir_test_data_1", dcir_test_1(body)?),
        0x34 => ("hardware_test_battery_dcir_test_data_2", dcir_test_2(body)?),
        0x29 => ("acm_configuration_change", acm_configuration(body)?),
        0x2b => ("stack_usage_statistics", stack_usage(body)?),
        0x33 => ("open_afe_ppg_settings_data", afe_ppg_settings(body)?),
        0x36 => ("charger_information", charger_information(body)?),
        0x37 => ("raw_ring_battery_voltage", raw_ring_battery_voltage(body)?),
        0x3d => (
            "charger_debug_information",
            charger_debug_information(body)?,
        ),
        0x3e => (
            "low_battery_notification_trigger",
            low_battery_trigger(body)?,
        ),
        0x3f => ("daily_drop_sample", daily_drop_sample(body)?),
        0x4a => (
            "fuel_gauge_capacity_delta_statistics",
            fuel_gauge_capacity_delta(body)?,
        ),
        0x3c => ("event_statistics_data", event_statistics(body)?),
        _ => return None,
    };
    v["kind"] = json!(name);
    v["subtype"] = json!(sub);
    Some(v)
}

/// `0x09` `sleep_statistics`: MCU power-state accounting, not user sleep. Ticks spent in deep
/// sleep, sleep and awake, and the power state (`pfsm_state`) the record belongs to. A
/// second record per transition has state `0x80` and a different split of the same period.
/// For records with states 1 to 8 the three counters sum to the `0x0c` period ticks (within
/// -282 to +213 ticks in 2797 of 2797 groups).
fn sleep_statistics(b: &[u8]) -> Option<Value> {
    if b.len() < 14 {
        return None;
    }
    Some(json!({
        "ticks_deep_sleep": u32_at(b, 1),
        "ticks_sleep": u32_at(b, 5),
        "ticks_awake": u32_at(b, 9),
        "pfsm_state": b[13],
    }))
}

/// `0x0a` `flash_usage_statistics`: ticks reading, writing and erasing flash in the period.
fn flash_usage(b: &[u8]) -> Option<Value> {
    if b.len() < 13 {
        return None;
    }
    Some(json!({
        "ticks_reading": u32_at(b, 1),
        "ticks_writing": u32_at(b, 5),
        "ticks_erasing": u32_at(b, 9),
    }))
}

/// `0x0c` `period_info_statistics`: ticks measuring in the last period, the time spent in
/// the last power state (0.1 s units on the wire) and that state. State 8 is the charger:
/// 90 of 91 battery events inside state-8 periods have `in_charger`, none of 258 outside.
/// The records tile time (their ticks sum to 99.9% of the capture span).
fn period_info(b: &[u8]) -> Option<Value> {
    if b.len() < 10 {
        return None;
    }
    Some(json!({
        "ticks_measuring": u32_at(b, 1),
        "time_in_last_state_s": u32_at(b, 5) as f64 / 10.0,
        "pfsm_state": b[9],
    }))
}

/// `0x0d` `ble_usage_statistics`: ticks in fast connection mode, slow mode and advertising.
fn ble_usage(b: &[u8]) -> Option<Value> {
    if b.len() < 13 {
        return None;
    }
    Some(json!({
        "ticks_fast_mode": u32_at(b, 1),
        "ticks_slow_mode": u32_at(b, 5),
        "ticks_advertising": u32_at(b, 9),
    }))
}

/// `0x15` `finger_detection`: hourly average, minimum and maximum of the IR LED 2 level and
/// the number of measurements (about one per 8.4 s). All four are
/// unsigned. Average and minimum are reported signed because 15 of 132 rows have a minimum
/// of 64743 to 65526 unsigned (-793 to -10 signed) and only the signed reading satisfies
/// `min <= avg <= max` on all rows.
fn finger_detection(b: &[u8]) -> Option<Value> {
    if b.len() < 9 {
        return None;
    }
    Some(json!({
        "average_ir_led2": u16_at(b, 1) as i16,
        "minimum_ir_led2": u16_at(b, 3) as i16,
        "maximum_ir_led2": u16_at(b, 5),
        "measurement_count": u16_at(b, 7),
    }))
}

/// `0x18` `ble_pairing_completed`. The meaning of the `bonded` byte (`0x93` in the one row)
/// is not established.
fn ble_pairing_completed(b: &[u8]) -> Option<Value> {
    if b.len() < 7 {
        return None;
    }
    Some(json!({
        "bonding_handle": b[1],
        "error_code": u32_at(b, 2),
        "bonded": b[6],
    }))
}

/// `0x19` `bond_information_removed`.
fn bond_information_removed(b: &[u8]) -> Option<Value> {
    if b.len() < 9 {
        return None;
    }
    Some(json!({
        "connection_handle": b[1],
        "handle_to_keep": b[2],
        "handle_to_remove": b[3],
        "number_of_devices": b[4],
        "error_code": u32_at(b, 5),
    }))
}

/// `0x1a` `event_sync_statistics`: one record per sync. The connection interval is not scaled
/// by the parser (24 in every row, 30 ms if the unit is 1.25 ms). Real syncs ran at 4.1 to
/// 6.2 kB/s and are followed by three empty polls.
fn event_sync_statistics(b: &[u8]) -> Option<Value> {
    if b.len() < 12 {
        return None;
    }
    Some(json!({
        "connection_interval": u16_at(b, 1),
        "synced_bytes": u32_at(b, 3),
        "sync_duration_ms": u32_at(b, 7),
        "mtu": b[11],
    }))
}

/// `0x23` `event_sync_cache_statistics`: four 24-bit read counts of the sync that the
/// preceding `0x1a` record describes. The event counts agree with the synced bytes (19.4
/// bytes per event on the largest sync); the header counts are assigned by field order only.
fn event_sync_cache(b: &[u8]) -> Option<Value> {
    if b.len() < 13 {
        return None;
    }
    Some(json!({
        "header_reads_from_cache": u24_at(b, 1),
        "header_reads_from_flash": u24_at(b, 4),
        "event_reads_from_cache": u24_at(b, 7),
        "event_reads_from_flash": u24_at(b, 10),
    }))
}

/// `0x2b` `stack_usage_statistics`: one record per day. The parser multiplies each `u16` by
/// 100 (bytes). The order of maximum usage and size per core follows the protobuf field
/// order and is not confirmed (900/4900/4000/8100 in the data).
fn stack_usage(b: &[u8]) -> Option<Value> {
    if b.len() < 13 {
        return None;
    }
    let x100 = |i: usize| u16_at(b, i) as u32 * 100;
    Some(json!({
        "cm0p_stack_max_usage": x100(1),
        "cm4_stack_max_usage": x100(3),
        "cm0p_stack_size": x100(5),
        "cm4_stack_size": x100(7),
        "measurement_duration_s": u32_at(b, 9),
    }))
}

/// `0x3c` `event_statistics_data`: the most frequent firmware events of the last hour, up to
/// three `(id, count)` entries sorted by count. `statistics_type` 1 is the event queue.
/// Flags: bit 0 `queue_jam`, bit 1 `queue_full`. The ids have no known names.
fn event_statistics(b: &[u8]) -> Option<Value> {
    if b.len() < 4 {
        return None;
    }
    let n = ((b.len() - 4) / 3).min(3);
    let events: Vec<Value> = (0..n)
        .map(|k| json!({ "id": b[4 + 3 * k], "count": u16_at(b, 5 + 3 * k) }))
        .collect();
    Some(json!({
        "statistics_index": b[1],
        "statistics_type": b[2],
        "queue_jam": b[3] & 1 != 0,
        "queue_full": b[3] & 2 != 0,
        "events": events,
    }))
}

/// `0x28` `afe_statistics_values`: how often each of the 11 AFE LED channels fired since the
/// previous record. Two records per period: part 0 has the total measurement count and LEDs
/// 0 to 4, part 1 has LEDs 5 to 10. The ring stores counts in units of 4 and the parser
/// multiplies by 4, as here. In the capture LEDs 0 and 1 fire together (equal counts), as do
/// 3 and 4; LED 5 and 7 to 10 never fire. Which physical LED each index is is not
/// established.
fn afe_statistics(b: &[u8]) -> Option<Value> {
    if b.len() < 14 {
        return None;
    }
    let times4 = |i: usize| u16_at(b, i) as u32 * 4;
    match b[1] {
        0 => Some(json!({
            "part": 0,
            "total_measurement_count": times4(2),
            "first_led": 0,
            "led_counts": (4..=12).step_by(2).map(times4).collect::<Vec<_>>(),
        })),
        1 => Some(json!({
            "part": 1,
            "first_led": 5,
            "led_counts": (2..=12).step_by(2).map(times4).collect::<Vec<_>>(),
        })),
        _ => None,
    }
}

const ACM_MODES: [&str; 5] = [
    "disabled",
    "orientation_change_detection",
    "movement_detection",
    "activity_monitoring",
    "double_tap_detection",
];

/// `0x29` `acm_configuration_change`: the accelerometer (ACM) setup the ring switched to. All
/// fields are `u8`; the parser rejects mode above 4, ODR 14 and above, range 5 and above
/// and gyroscope range 9 and above. ODR codes 1 to 13 start at 0.78 Hz and double per step
/// (7 is 50 Hz, 10 is 400 Hz for the accelerometer). Range 1 to 4 is 2, 4, 8, 16 g. In the
/// capture the gyroscope is off, and 279 of 311 state-6 periods are followed by activity
/// monitoring.
fn acm_configuration(b: &[u8]) -> Option<Value> {
    if b.len() < 8 || b[1] > 4 || b[2] >= 14 || b[3] >= 5 || b[4] >= 14 || b[5] >= 9 {
        return None;
    }
    let mut v = json!({
        "accelerometer_mode": b[1],
        "mode_name": ACM_MODES[b[1] as usize],
        "accelerometer_odr": b[2],
        "accelerometer_range": b[3],
        "gyroscope_odr": b[4],
        "gyroscope_range": b[5],
        "enabled_event_mask": b[6],
        "requested_fifo_sample_depth": b[7],
    });
    if (1..=13).contains(&b[2]) {
        v["accelerometer_odr_hz"] = json!(0.78125 * 2f64.powi(b[2] as i32 - 1));
    }
    if (1..=4).contains(&b[3]) {
        v["accelerometer_range_g"] = json!(1u32 << b[3]);
    }
    Some(v)
}

const PD_MASKS: [&str; 7] = [
    "pd1",
    "pd2",
    "pd1+pd2",
    "pd3",
    "pd1+pd3",
    "pd2+pd3",
    "pd1+pd2+pd3",
];

/// One 6-byte parameter set of `0x33` for AFE hardware id 1 (MAX86171).
fn afe_param_set(p: &[u8]) -> Value {
    let pd = |m: u8| PD_MASKS.get(m as usize).copied();
    let tint = [14.6, 29.2, 58.6, 117.0][(p[2] >> 6) as usize];
    json!({
        "ppg_measurement_slot": p[0] & 0x0f,
        "led_channel_description_id": p[0] >> 4,
        "led_current_ma": p[1] as f64 / 2.0,
        "ppg1_channel_pd": pd(p[2] & 7),
        "ppg2_channel_pd": pd((p[2] >> 3) & 7),
        "meas_tint_us": tint,
        "adc_range": p[3] & 3,
        "dac_offset": (p[3] >> 2) & 3,
        "average_in_measurement_sample": (p[3] >> 4) & 3,
        "hr_feature_mask": p[3] >> 6,
        "pd_setlng": p[4] & 0x0f,
        "led_setlng": (p[4] >> 4) & 7,
        "led_range": p[5] as u16 + (((p[4] >> 7) as u16) << 8),
    })
}

/// `0x33` `open_afe_ppg_settings_data`: PPG measurement settings the ring applied, logged when
/// the closed-loop LED current changes. `afe_hwid` 1 is the MAX86171, 2 the MAX86173, 3 the
/// MAX86178; only hardware id 1 occurs and only its bit layout is decoded, other ids keep
/// the raw parameter bytes. A body has one parameter set (8 bytes, 1745 rows) or two
/// (14 bytes, 2154 rows, slot 0 and slot 1). The reference decoder requires 12 bytes, so it
/// rejects the one-set form; its bit layout is assumed to be the same. In the capture
/// `adc_range`, `dac_offset`, `average`, `hr_feature_mask`, tint and both `setlng` fields never
/// vary. The meaning of `led_range` and of the channel ids (10, 12, 13, 14) is not established.
fn afe_ppg_settings(b: &[u8]) -> Option<Value> {
    if b.len() < 8 {
        return None;
    }
    let sets: Vec<&[u8]> = b[2..].chunks_exact(6).take(2).collect();
    let decoded: Vec<Value> = if b[1] == 1 {
        sets.iter().map(|p| afe_param_set(p)).collect()
    } else {
        sets.iter()
            .map(|p| json!({ "raw": hex::encode(p) }))
            .collect()
    };
    Some(json!({
        "afe_hwid": b[1],
        "sets": decoded,
        "accepted_by_native": b.len() >= 12,
    }))
}

/// Reasons a charge ended (`0x20`), from the native `ChargingEndedReasons`.
pub fn charging_ended_reason_name(code: u8) -> Option<&'static str> {
    Some(match code {
        0 => "not_ended",
        1 => "done",
        2 => "interrupted_by_user",
        3 => "interrupted_by_low_temp",
        4 => "interrupted_by_high_temp",
        5 => "charger_reported_fault_state",
        6 => "cause_unknown",
        _ => return None,
    })
}

/// `0x20` `charging_ended_statistics`: summary of one charge, written about 11 ds after the
/// `state_change` that ends it. The duration is in seconds and starts about 64 s after
/// `state_change` 8 (3 of 3 rows with both events). In the capture reason 2 (user) occurs 4
/// times and reason 1 (done) once, for the charge from 90% to 100%.
fn charging_ended(b: &[u8]) -> Option<Value> {
    if b.len() < 12 {
        return None;
    }
    let mut v = json!({
        "charging_duration_s": u16_at(b, 1),
        "estimated_time_in_cc_phase_s": u16_at(b, 3),
        "battery_pct_start": b[5],
        "battery_pct_end": b[6],
        "battery_mv_start": u16_at(b, 7),
        "battery_mv_end": u16_at(b, 9),
        "ended_reason": b[11],
    });
    if let Some(n) = charging_ended_reason_name(b[11]) {
        v["ended_reason_name"] = json!(n);
    }
    Some(v)
}

/// `0x27` `charging_ended_statistics_continued`: follows `0x20` by 1 ds. Temperatures are
/// raw `u16` (2804 to 3324, which fits 0.01 C; the unit is not in the code). The slope
/// duration is in seconds and 5 to 25 s shorter than the charge in `0x20`.
fn charging_ended_continued(b: &[u8]) -> Option<Value> {
    if b.len() < 13 {
        return None;
    }
    Some(json!({
        "max_battery_mv": u16_at(b, 1),
        "temp_before_charging": u16_at(b, 3),
        "max_temp_during_charging": u16_at(b, 5),
        "slope_meas_mv_start": u16_at(b, 7),
        "slope_meas_mv_end": u16_at(b, 9),
        "slope_meas_duration_s": u16_at(b, 11),
    }))
}

/// `0x14` `fuel_gauge_statistics`: the battery fuel gauge (a MAX1726x or MAX17301 style IC
/// by its registers) every 6000 ds, plus a record at each charge start and end. The state of
/// charge is the gauge's RepSOC (`u16 / 256`, relative to its reported full capacity) and
/// runs below the `0x24` level, which is about 1.38 times larger (fit over 175 pairs:
/// `level = 1.381 * pct + 0.84`, RMSE 3.1 points; the gauge's FullCapRep over FullCapNom is
/// 1.381). Current is signed microamps (negative on discharge, 18253 to 18353 on the charger),
/// remaining capacity microamp-hours quantized to 5. The coulomb counter is a signed 24-bit
/// big-endian value, but bytes 11 and 12 are 0 in all 1072 rows, so it is the low byte of a
/// register that wraps at 256 (5 uAh per count, rising while charging).
fn fuel_gauge_statistics(b: &[u8]) -> Option<Value> {
    if b.len() < 14 {
        return None;
    }
    let coulomb = ((b[11] as i8 as i32) << 16) | ((b[12] as i32) << 8) | b[13] as i32;
    Some(json!({
        // not `battery_pct`: open_health selects the `0x24` level by that key
        "soc_pct": u16_at(b, 1) as f64 / 256.0,
        "average_battery_mv": u16_at(b, 3),
        "average_current_ua": u32_at(b, 5) as i32,
        "remaining_capacity_uah": u16_at(b, 9),
        "coulomb_counter": coulomb,
    }))
}

/// `0x1e` `fuel_gauge_register_dump`: gauge registers (one row). `dump_type` 0 is loaded from
/// storage, 1 is registers stored. Names follow the protobuf field order.
fn fuel_gauge_register_dump(b: &[u8]) -> Option<Value> {
    if b.len() < 14 {
        return None;
    }
    Some(json!({
        "dump_type": b[1],
        "is_valid": b[2] != 0,
        "struct_version": b[3],
        "reg_r_combo": u16_at(b, 4),
        "reg_temp_co": u16_at(b, 6),
        "reg_full_cap_rep": u16_at(b, 8),
        "reg_cycles": u16_at(b, 10),
        "reg_full_cap_nom": u16_at(b, 12),
    }))
}

/// `0x21` `fuel_gauge_logging_registers` (one row; a logged copy of the
/// registers agrees). Cycles has a 1% LSB (4213 is 42.13
/// cycles), capacities are in 5 uAh units (4821 is 24.1 mAh, 3339 is 16.7 mAh).
fn fuel_gauge_logging_registers(b: &[u8]) -> Option<Value> {
    if b.len() < 11 {
        return None;
    }
    Some(json!({
        "cycles_register": u16_at(b, 1),
        "full_cap_rep_register": u16_at(b, 3),
        "full_cap_nom_register": u16_at(b, 5),
        "learncfg_register": u16_at(b, 7),
        "vf_soc_register": u16_at(b, 9),
    }))
}

/// `0x1f` `ring_hw_information` (one row). The motion sensor, AFE and flash codes are
/// enum values. `ring_size` is the size number, `battery_type` has no known enum.
fn ring_hw_information(b: &[u8]) -> Option<Value> {
    if b.len() < 10 {
        return None;
    }
    let acm = match b[7] {
        0 => "not_initialized",
        1 => "bmi160",
        2 => "icm42605",
        3 => "bmi270",
        4 => "bma456",
        _ => "unknown",
    };
    let afe = match b[8] {
        0 => "not_initialized",
        1 => "max86171",
        2 => "max86173",
        3 => "max86178",
        _ => "unknown",
    };
    let eflash = match b[9] {
        1 => "gd25",
        2 => "mx25",
        _ => "unknown",
    };
    Some(json!({
        "hw_version": b[1],
        "ring_size": b[2],
        "battery_type": u32_at(b, 3),
        "acm_type": b[7],
        "acm_name": acm,
        "afe_type": b[8],
        "afe_name": afe,
        "eflash_type": b[9],
        "eflash_name": eflash,
    }))
}

/// `0x37` `raw_ring_battery_voltage`: a 13-bit first voltage in millivolts followed by byte
/// deltas. Byte 1 bit 0 is `continued`, bits 1 and 2 `interval_type`. Signedness and scale of
/// the deltas are not set in the parser. No rows in the capture.
fn raw_ring_battery_voltage(b: &[u8]) -> Option<Value> {
    if b.len() < 3 {
        return None;
    }
    Some(json!({
        "continued": b[1] & 1 != 0,
        "interval_type": (b[1] >> 1) & 3,
        "first_raw_voltage_mv": (b[1] >> 3) as u16 | (b[2] as u16) << 5,
        "battery_voltage_deltas_mv": b[3..],
    }))
}

/// `0x3e` `low_battery_notification_trigger`: three `u8`. No rows in the capture.
fn low_battery_trigger(b: &[u8]) -> Option<Value> {
    if b.len() < 4 {
        return None;
    }
    Some(json!({ "trigger_id": b[1], "threshold_value": b[2], "triggering_value": b[3] }))
}

/// `0x3f` `daily_drop_sample`. No rows in the capture.
fn daily_drop_sample(b: &[u8]) -> Option<Value> {
    if b.len() < 8 {
        return None;
    }
    Some(json!({
        "battery_level": b[1],
        "delta": b[2],
        "battery_low_limit": b[3],
        "avg_discharge_rate": u16_at(b, 4),
        "runtime_estimate": u16_at(b, 6),
    }))
}

/// `0x4a` `fuel_gauge_capacity_delta_statistics`. Byte 1 packs `struct_version` (bits 0 to 2)
/// and `measurement_reset` (bit 7); bits 3 to 6 have no field. Cell voltages convert as
/// `(raw * 625 + 4000) / 8000` millivolts, the state of charge as `raw / 256`. No rows in
/// the capture.
fn fuel_gauge_capacity_delta(b: &[u8]) -> Option<Value> {
    if b.len() < 14 {
        return None;
    }
    let mv = |i: usize| (u16_at(b, i) as u32 * 625 + 4000) / 8000;
    Some(json!({
        "version_flags": b[1],
        "struct_version": b[1] & 7,
        "measurement_reset": b[1] >> 7 != 0,
        "cap_delta_uah": u32_at(b, 2) as i32,
        "avg_current_register": u16_at(b, 6),
        "avg_v_cell_mv": mv(8),
        "vf_ocv_mv": mv(10),
        "vf_soc_pct": u16_at(b, 12) as f64 / 256.0,
    }))
}

/// `0x36` `charger_information`: records the charger sends about itself, accumulated across
/// records into firmware and serial number, link parameters or self-test
/// results. Byte 1 bit 7 is a flush flag, bits 0 to 6 the record `kind` (0 to 9). Only the
/// kinds with a fixed meaning are named: 0 has the firmware version and the start of the
/// serial number (ASCII), 1 continues the serial number, 4 has the passed and failed
/// self-test masks. The others keep their bytes. No rows in the capture.
fn charger_information(b: &[u8]) -> Option<Value> {
    if b.len() < 4 {
        return None;
    }
    let kind = b[1] & 0x7f;
    let mut v = json!({ "record_kind": kind, "flush_flag": b[1] >> 7 != 0 });
    match kind {
        0 => {
            v["fw_version"] = json!(format!("{}.{}.{}", b[2], b[3], b[4.min(b.len() - 1)]));
            v["psn_part"] =
                json!(String::from_utf8_lossy(b.get(5..).unwrap_or(&[])).trim_end_matches('\0'));
        }
        1 => v["psn_part"] = json!(String::from_utf8_lossy(&b[2..]).trim_end_matches('\0')),
        4 if b.len() >= 10 => {
            v["passed_mask"] = json!(u32_at(b, 2));
            v["failed_mask"] = json!(u32_at(b, 6));
        }
        _ => v["raw"] = json!(hex::encode(&b[2..])),
    }
    Some(v)
}

/// `0x3d` `charger_debug_information`: a header (`part` 0) then data parts (`part` 1) that the
/// accumulated until `data_part_count` parts arrive. The header has the
/// charger type (0 wall, 1 or 2 Nomad), the self-test id, the part count, the total data length and
/// a detailed result code. No rows in the capture.
fn charger_debug_information(b: &[u8]) -> Option<Value> {
    if b.len() < 3 {
        return None;
    }
    match b[1] {
        0 if b.len() >= 9 => Some(json!({
            "part": 0,
            "charger_type": b[2],
            "self_test_id": b[3],
            "data_part_count": b[4],
            "total_data_length": u16_at(b, 5),
            "detailed_result_code": u16_at(b, 7),
        })),
        1 => Some(json!({ "part": 1, "data": hex::encode(&b[2..]) })),
        _ => None,
    }
}

/// Name of a hardware test id (the ordinal of the `RingHardwareTestID` enum), used by the factory
/// test records `0x25`, `0x26` and `0x2a`. These ids are not the self-test ids of `0x79`: id 8 is
/// the voltage domain test here and the battery voltage test there.
pub fn hardware_test_name(id: u8) -> Option<&'static str> {
    Some(match id {
        0 => "psoc_core",
        1 => "ble",
        2 => "accelerometer",
        3 => "ext_flash",
        4 => "fuel_gauge",
        5 => "buck_boost",
        6 => "afe",
        7 => "digital_temperature",
        8 => "voltage_domain",
        9 => "afe_spi_leakage",
        10 => "mcu_pin_configuration",
        11 => "pin_adc_check",
        12 => "pin_leakage",
        13 => "adjacent_pin_adc_check",
        14 => "battery_dcir",
        15 => "load_generation",
        16 => "external_clock_test",
        _ => return None,
    })
}

fn i16_at(b: &[u8], i: usize) -> i16 {
    u16_at(b, i) as i16
}

fn with_test_name(mut v: Value, id: u8) -> Value {
    if let Some(n) = hardware_test_name(id) {
        v["test_name"] = json!(n);
    }
    v
}

/// The factory hardware test run. One run is written when a test is started over the link (all 14
/// tests of the reference capture, 224.6 s in total, while connected and with the ring off the
/// finger; not at boot or on the charger). Per test `i`: `0x2a` kind 1 (announce), `state_change`
/// 30 ("HW test start"), the power records and `0x25`, the test's own data (`0x2d`, `0x2e`,
/// `0x32`, `0x34`), `state_change` 1 ("HW test end"), `0x26` parts 0, 1 and 2, `0x2a` kind 2
/// (result). The run is framed by `0x2a` kind 0 and kind 3.
///
/// `0x25` `hardware_test_start_values` (len >= 13): test id @1, u16 nominal duration in seconds
/// @2 (test 8 ran 29.3 s of 30), argument count @4 (0 to 2), u32 arguments @5 and @9. Test 8
/// arguments look like rail selections and millivolts (4 with 3250, 4 with 2500).
fn hardware_test_start(b: &[u8]) -> Option<Value> {
    if b.len() < 13 {
        return None;
    }
    Some(with_test_name(
        json!({
            "test_id": b[1],
            "test_duration_s": u16_at(b, 2),
            "valid_argument_count": b[4],
            "argument1": u32_at(b, 5),
            "argument2": u32_at(b, 9),
        }),
        b[1],
    ))
}

/// One part of `0x26` `hardware_test_result_values`. The result comes in three consecutive records
/// (byte 1 is the part); [`hardware_test_results`] assembles them.
///
/// * part 0 (len >= 13): test id @2, u32 duration @3, i32 average current @7, i16 temperature @11
///   (0.01 C; 2922 in all 14 tests, latched once for the run),
/// * part 1 (len >= 6): u16 battery voltage at start @2 and end @4 (mV, 3874 in all 14 tests),
/// * part 2 (len >= 10): i32 minimum current @2 and maximum current @6. Currents are negative on
///   discharge and the unit is assumed to be microamps like the gauge; minimum and maximum come in
///   steps of 400 and are not ordered in two rows (maximum -51200 in tests 13 and 10).
fn hardware_test_result_part(b: &[u8]) -> Option<Value> {
    if b.len() < 6 {
        return None;
    }
    match b[1] {
        0 if b.len() >= 13 => Some(with_test_name(
            json!({
                "part": 0,
                "test_id": b[2],
                "test_duration_s": u32_at(b, 3),
                "average_current": u32_at(b, 7) as i32,
                "temperature_c": i16_at(b, 11) as f64 / 100.0,
            }),
            b[2],
        )),
        1 => Some(json!({ "part": 1, "start_vbat_mv": u16_at(b, 2), "end_vbat_mv": u16_at(b, 4) })),
        2 if b.len() >= 10 => Some(json!({
            "part": 2,
            "minimum_current": u32_at(b, 2) as i32,
            "maximum_current": u32_at(b, 6) as i32,
        })),
        _ => None,
    }
}

/// A hardware test result assembled from the three `0x26` parts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HardwareTestResult {
    pub test_id: u8,
    pub test_duration_s: u32,
    pub average_current: i32,
    pub temperature_c: f64,
    pub start_vbat_mv: u16,
    pub end_vbat_mv: u16,
    pub minimum_current: i32,
    pub maximum_current: i32,
}

/// Assemble `0x26` bodies in the order the ring wrote them. Part 0 starts a result and discards
/// any earlier unfinished one, part 1 needs part 0, part 2 needs both and emits the result, like
/// the reference parser. Records out of order are skipped.
pub fn hardware_test_results<'a, I: IntoIterator<Item = &'a [u8]>>(
    bodies: I,
) -> Vec<HardwareTestResult> {
    let mut out = Vec::new();
    let mut p0: Option<(u8, u32, i32, f64)> = None;
    let mut p1: Option<(u16, u16)> = None;
    for b in bodies {
        let Some(v) = hardware_test_result_part(b) else {
            continue;
        };
        match v["part"].as_u64() {
            Some(0) => {
                p0 = Some((
                    b[2],
                    u32_at(b, 3),
                    u32_at(b, 7) as i32,
                    i16_at(b, 11) as f64 / 100.0,
                ));
                p1 = None;
            }
            Some(1) if p0.is_some() => p1 = Some((u16_at(b, 2), u16_at(b, 4))),
            Some(2) => {
                if let (Some((id, dur, avg, temp)), Some((v0, v1))) = (p0.take(), p1.take()) {
                    out.push(HardwareTestResult {
                        test_id: id,
                        test_duration_s: dur,
                        average_current: avg,
                        temperature_c: temp,
                        start_vbat_mv: v0,
                        end_vbat_mv: v1,
                        minimum_current: u32_at(b, 2) as i32,
                        maximum_current: u32_at(b, 6) as i32,
                    });
                }
            }
            _ => {}
        }
    }
    out
}

/// `0x2a` `field_test_information`: framing of the factory test run, variant in byte 1 (4 and above
/// are rejected): 0 `test_start` (number of tests @2), 1 `test_configuration` (test index @2, test id
/// @3), 2 `test_completion` (index @2, id @3, result code @4) and 3 `test_end` (tests run @2, last
/// result code @3). The reference run has result code 0 everywhere, which is read as a pass.
fn field_test_information(b: &[u8]) -> Option<Value> {
    if b.len() < 3 {
        return None;
    }
    let status = [
        "test_start",
        "test_configuration",
        "test_completion",
        "test_end",
    ]
    .get(b[1] as usize)?;
    let need = [3usize, 4, 5, 4][b[1] as usize];
    if b.len() < need {
        return None;
    }
    let mut v = json!({ "variant": b[1], "status": status });
    match b[1] {
        0 => v["number_of_hw_tests"] = json!(b[2]),
        1 => {
            v["test_index"] = json!(b[2]);
            v = with_test_name(v, b[3]);
            v["hw_test_identifier"] = json!(b[3]);
        }
        2 => {
            v["test_index"] = json!(b[2]);
            v = with_test_name(v, b[3]);
            v["hw_test_identifier"] = json!(b[3]);
            v["hw_test_result_code"] = json!(b[4]);
        }
        _ => {
            v["number_of_tests_ran"] = json!(b[2]);
            v["last_hw_result_code"] = json!(b[3]);
        }
    }
    Some(v)
}

/// `0x2d` `hardware_test_pin_adc_check_data` (len >= 12): one pin of the pin ADC check, 19 pins
/// times 2 check types per run. Port @1, pin @2, check type @3 (0: four samples rising from about
/// 0 mV, 1: falling from about 1800 mV, probably precharge low and high), four `i16` ADC readings in
/// millivolts @4, @6, @8, @10. Byte 12 repeats the test argument and is not part of the message.
fn pin_adc_check(b: &[u8]) -> Option<Value> {
    if b.len() < 12 {
        return None;
    }
    Some(json!({
        "pin_port_number": b[1],
        "pin_number": b[2],
        "adc_check_type": b[3],
        "adc_results_mv": [i16_at(b, 4), i16_at(b, 6), i16_at(b, 8), i16_at(b, 10)],
    }))
}

/// `0x2e` `hardware_test_adjacent_pin_adc_check_data` (len >= 7): reading on an output pin next to
/// a driven input pin. A reading of a few millivolts (3 to 7 in the capture) means no short.
fn adjacent_pin_adc_check(b: &[u8]) -> Option<Value> {
    if b.len() < 7 {
        return None;
    }
    Some(json!({
        "input_port_number": b[1],
        "input_pin_number": b[2],
        "output_port_number": b[3],
        "output_pin_number": b[4],
        "adc_result_mv": u16_at(b, 5),
    }))
}

/// `0x32` `hardware_test_battery_dcir_test_data_1` (len >= 13): internal resistance test, six `u16`.
/// The resistance equals `1e5 * (mean(v1, v3) - v2) / current` in the capture (297 for 17.5 mV and
/// 5900), which fixes the relative units but not the absolute ones: 1 mOhm and 10 uA, or 10 uOhm and
/// mA.
fn dcir_test_1(b: &[u8]) -> Option<Value> {
    if b.len() < 13 {
        return None;
    }
    Some(json!({
        "battery_dcir_resistance": u16_at(b, 1),
        "measured_battery_mv_v1": u16_at(b, 3),
        "measured_battery_mv_v2": u16_at(b, 5),
        "measured_battery_mv_v3": u16_at(b, 7),
        "estimator_current": u16_at(b, 9),
        "vled_ir_led_mv": u16_at(b, 11),
    }))
}

/// `0x34` `hardware_test_battery_dcir_test_data_2` (len >= 9): battery current with the load on and
/// off (same unit as `0x32`), gauge state of charge at the start in percent (44 against 45.0 from
/// the `0x14` record before it) and battery temperature at the start (0.01 C assumed).
fn dcir_test_2(b: &[u8]) -> Option<Value> {
    if b.len() < 9 {
        return None;
    }
    Some(json!({
        "battery_current_load_on": u16_at(b, 1),
        "battery_current_load_off": u16_at(b, 3),
        "gauge_soc_percent_at_start": u16_at(b, 5),
        "battery_temperature_at_start": u16_at(b, 7),
    }))
}

/// `0x22` `buffer_wrapped` (len >= 6): the event log in flash filled and began overwriting its
/// oldest events. `oldest_timestamp` is the ring time of the oldest event kept, in deciseconds
/// (the reference parser multiplies it by 100 for another header kind, `0xfd`). One row in 17.5 days, 10.7 days after boot.
fn buffer_wrapped(b: &[u8]) -> Option<Value> {
    if b.len() < 6 {
        return None;
    }
    Some(json!({ "buffer_id": b[1], "oldest_timestamp_ds": u32_at(b, 2) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn power_state_group() {
        // 63030 deep, 4111 sleep, 655 awake ticks, state 0x80
        let v = decode(&hex::decode("0936f600000f1000008f02000080").unwrap()).unwrap();
        assert_eq!(v["kind"], "sleep_statistics");
        assert_eq!(
            (
                v["ticks_deep_sleep"].as_u64(),
                v["ticks_sleep"].as_u64(),
                v["ticks_awake"].as_u64()
            ),
            (Some(63030), Some(4111), Some(655))
        );
        assert_eq!(v["pfsm_state"], 0x80);
        // 3,010,560 ticks (91.9 s) measured, 393.6 s in state 8
        let v = decode(&hex::decode("0c00f02d00600f000008").unwrap()).unwrap();
        assert_eq!(v["ticks_measuring"], 3_010_560);
        assert!((v["time_in_last_state_s"].as_f64().unwrap() - 393.6).abs() < 1e-9);
        assert_eq!(v["pfsm_state"], 8);
        let v = decode(&[0x0a, 1, 0, 0, 0, 123, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        assert_eq!(
            (v["ticks_reading"].as_u64(), v["ticks_writing"].as_u64()),
            (Some(1), Some(123))
        );
        let v = decode(&[0x0d, 0, 0, 0, 0, 0, 0, 0, 0, 0x40, 0x9c, 0, 0]).unwrap();
        assert_eq!(v["ticks_advertising"], 40_000);
        assert!(decode(&[0x09, 1, 2, 3]).is_none());
    }

    #[test]
    fn finger_detection_signed_min() {
        // avg 1597, min -793 (0xfce7), max 42521, 322 measurements
        let v = decode(&hex::decode("153d06e7fc19a64201").unwrap()).unwrap();
        assert_eq!(v["average_ir_led2"], 1597);
        assert_eq!(v["minimum_ir_led2"], -793);
        assert_eq!(v["maximum_ir_led2"], 42521);
        assert_eq!(v["measurement_count"], 322);
    }

    #[test]
    fn sync_and_event_statistics() {
        // 24, 2496 bytes, 400 ms, mtu 203
        let v = decode(&hex::decode("1a1800c009000090010000cb").unwrap()).unwrap();
        assert_eq!(
            (v["synced_bytes"].as_u64(), v["sync_duration_ms"].as_u64()),
            (Some(2496), Some(400))
        );
        let v = decode(&[0x23, 1, 0, 0, 2, 0, 0, 0x94, 0, 0, 5, 0, 0]).unwrap();
        assert_eq!(v["header_reads_from_flash"], 2);
        assert_eq!(v["event_reads_from_cache"], 148);
        assert_eq!(v["event_reads_from_flash"], 5);
        let v = decode(&hex::decode(concat!("3cff0100", "02cd3f", "09ee1b", "01c405")).unwrap())
            .unwrap();
        assert_eq!(v["events"][0]["id"], 2);
        assert_eq!(v["events"][0]["count"], 16333);
        assert_eq!(v["events"][2]["count"], 1476);
        assert_eq!(v["queue_full"], false);
    }

    #[test]
    fn afe_and_acm() {
        // part 0: total 500 (125 x 4), LEDs 0..4 = 0, 0, 0, 500, 500; part 1: LED 6 = 20
        let v = decode(&hex::decode(concat!("28007d00000000000000", "7d007d00")).unwrap()).unwrap();
        assert_eq!(v["total_measurement_count"], 500);
        assert_eq!(v["led_counts"], json!([0, 0, 0, 500, 500]));
        let v = decode(&hex::decode("2801000000000500000000000000").unwrap()).unwrap();
        assert_eq!(v["first_led"], 5);
        assert_eq!(v["led_counts"], json!([0, 0, 20, 0, 0, 0]));
        // activity monitoring, 50 Hz, 4 g, gyro off, fifo 25
        let v = decode(&[0x29, 3, 7, 2, 0, 0, 0, 25]).unwrap();
        assert_eq!(v["mode_name"], "activity_monitoring");
        assert_eq!(v["accelerometer_odr_hz"], 50.0);
        assert_eq!(v["accelerometer_range_g"], 4);
        assert_eq!(
            decode(&[0x29, 4, 10, 3, 0, 0, 4, 0]).unwrap()["accelerometer_odr_hz"],
            400.0
        );
        assert_eq!(
            decode(&[0x29, 1, 4, 2, 0, 0, 1, 25]).unwrap()["accelerometer_odr_hz"],
            6.25
        );
        assert!(decode(&[0x29, 5, 7, 2, 0, 0, 0, 25]).is_none());
    }

    #[test]
    fn afe_ppg_settings_bits() {
        // slot 0 id 12, 3 mA, PD2 / PD1, tint 0, dac 3, hr mask 3, led_range 8; then slot 1 id 13
        let v = decode(&hex::decode("3301c00601cc0008d10610cc0008").unwrap()).unwrap();
        assert_eq!(v["afe_hwid"], 1);
        let first = &v["sets"][0];
        assert_eq!(
            (
                first["ppg_measurement_slot"].as_u64(),
                first["led_channel_description_id"].as_u64()
            ),
            (Some(0), Some(12))
        );
        assert_eq!(first["led_current_ma"], 3.0);
        assert_eq!(
            (
                first["ppg1_channel_pd"].as_str(),
                first["ppg2_channel_pd"].as_str()
            ),
            (Some("pd2"), Some("pd1"))
        );
        assert_eq!(
            (
                first["dac_offset"].as_u64(),
                first["hr_feature_mask"].as_u64(),
                first["led_range"].as_u64()
            ),
            (Some(3), Some(3), Some(8))
        );
        let second = &v["sets"][1];
        assert_eq!(
            (
                second["ppg_measurement_slot"].as_u64(),
                second["led_channel_description_id"].as_u64()
            ),
            (Some(1), Some(13))
        );
        assert_eq!(second["ppg2_channel_pd"], "pd1+pd2");
        assert_eq!(v["accepted_by_native"], true);
        // one-set form, 9th bit of led_range from p4 bit 7
        let v = decode(&hex::decode("3301a0f000cc8001").unwrap()).unwrap();
        assert_eq!(v["sets"].as_array().unwrap().len(), 1);
        assert_eq!(v["sets"][0]["led_current_ma"], 120.0);
        assert_eq!(v["sets"][0]["led_range"], 257);
        assert_eq!(v["accepted_by_native"], false);
        assert!(
            decode(&hex::decode("3302c00601cc0008").unwrap()).unwrap()["sets"][0]["raw"]
                .is_string()
        );
    }

    #[test]
    fn charger_and_fuel_gauge() {
        // 417 s charge, 17 s in CC, 34% to 46%, 3790 mV to 3877 mV, stopped by the user
        let v = decode(&hex::decode("20a1011100222ef80e250f02").unwrap()).unwrap();
        assert_eq!(v["charging_duration_s"], 417);
        assert_eq!(
            (
                v["battery_pct_start"].as_u64(),
                v["battery_pct_end"].as_u64()
            ),
            (Some(34), Some(46))
        );
        assert_eq!(v["ended_reason_name"], "interrupted_by_user");
        let v = decode(&[
            0x27, 0x80, 0x0f, 0x28, 0x0b, 0x6a, 0x0b, 0xd0, 0x0e, 0xf0, 0x0f, 0x95, 0x01,
        ])
        .unwrap();
        assert_eq!(
            (
                v["max_battery_mv"].as_u64(),
                v["slope_meas_duration_s"].as_u64()
            ),
            (Some(3968), Some(405))
        );
        // 46.5% (0x2e80), 3877 mV, 18300 uA, remaining 9000 uAh, counter 0x74
        let b = hex::decode("14802e250f7c4700002823000074").unwrap();
        let v = decode(&b).unwrap();
        assert_eq!(v["soc_pct"], 46.5);
        assert_eq!(v["average_current_ua"], 18300);
        assert_eq!(v["remaining_capacity_uah"], 9000);
        assert_eq!(v["coulomb_counter"], 0x74);
        // negative current
        let mut b = b.clone();
        b[5..9].copy_from_slice(&(-88i32).to_le_bytes());
        assert_eq!(decode(&b).unwrap()["average_current_ua"], -88);
        // gauge registers: cycles 4213, full cap rep 4821, nominal 3339
        let v = decode(&hex::decode("217510d5120b0dc6447267").unwrap()).unwrap();
        assert_eq!(
            (
                v["cycles_register"].as_u64(),
                v["full_cap_rep_register"].as_u64(),
                v["full_cap_nom_register"].as_u64()
            ),
            (Some(4213), Some(4821), Some(3339))
        );
        assert_eq!(v["vf_soc_register"], 0x6772);
        let v = decode(&hex::decode("1f090c00000000010102").unwrap()).unwrap();
        assert_eq!(
            (
                v["acm_name"].as_str(),
                v["afe_name"].as_str(),
                v["eflash_name"].as_str()
            ),
            (Some("bmi160"), Some("max86171"), Some("mx25"))
        );
        assert_eq!(v["ring_size"], 12);
        // 4.18 V cell: raw 0xd6d0 = 54992 -> (54992 * 625 + 4000) / 8000 = 4296 mV
        let mut b = vec![0x4a, 0x81];
        b.extend((-1500i32).to_le_bytes());
        b.extend([0, 0]);
        b.extend(54992u16.to_le_bytes());
        b.extend(54992u16.to_le_bytes());
        b.extend(0x3c00u16.to_le_bytes());
        let v = decode(&b).unwrap();
        assert_eq!(
            (
                v["struct_version"].as_u64(),
                v["measurement_reset"].as_bool()
            ),
            (Some(1), Some(true))
        );
        assert_eq!(
            (
                v["cap_delta_uah"].as_i64(),
                v["avg_v_cell_mv"].as_u64(),
                v["vf_soc_pct"].as_f64()
            ),
            (Some(-1500), Some(4296), Some(60.0))
        );
        let v = decode(&[0x37, 0x0b, 0x7e, 1, 0xfe]).unwrap();
        assert_eq!(v["continued"], true);
        assert_eq!(v["first_raw_voltage_mv"], 1 | 0x7e << 5);
        assert_eq!(decode(&[0x3e, 1, 20, 18]).unwrap()["threshold_value"], 20);
        assert_eq!(
            decode(&[0x3f, 50, 3, 20, 5, 0, 7, 0]).unwrap()["runtime_estimate"],
            7
        );
        let v = decode(&[0x36, 0x80, 1, 2, 3, b'A', b'B', 0]).unwrap();
        assert_eq!(
            (v["record_kind"].as_u64(), v["flush_flag"].as_bool()),
            (Some(0), Some(true))
        );
        let v = decode(&[0x3d, 0, 1, 8, 2, 20, 0, 5, 0]).unwrap();
        assert_eq!(
            (
                v["charger_type"].as_u64(),
                v["total_data_length"].as_u64(),
                v["detailed_result_code"].as_u64()
            ),
            (Some(1), Some(20), Some(5))
        );
        assert_eq!(decode(&[0x3d, 1, 0xaa]).unwrap()["data"], "aa");
    }

    #[test]
    fn factory_hardware_test_records() {
        // voltage domain test, 30 s, two arguments (4, 3250)
        let b = hex::decode("25081e000204000000b20c0000").unwrap();
        let v = decode(&b).unwrap();
        assert_eq!(
            (
                v["test_name"].as_str(),
                v["test_duration_s"].as_u64(),
                v["argument2"].as_u64()
            ),
            (Some("voltage_domain"), Some(30), Some(3250))
        );
        // three-part result: test 14, 7 s, -1740, 27.60 C, 3874 mV, min -6000, max -400
        let mut p0 = vec![0x26, 0, 14];
        p0.extend(7u32.to_le_bytes());
        p0.extend((-1740i32).to_le_bytes());
        p0.extend(2760i16.to_le_bytes());
        let mut p1 = vec![0x26, 1];
        p1.extend(3874u16.to_le_bytes());
        p1.extend(3874u16.to_le_bytes());
        let mut p2 = vec![0x26, 2];
        p2.extend((-6000i32).to_le_bytes());
        p2.extend((-400i32).to_le_bytes());
        assert_eq!(decode(&p0).unwrap()["temperature_c"], 27.6);
        let r = hardware_test_results([&p0[..], &p1[..], &p2[..]]);
        assert_eq!(r.len(), 1);
        assert_eq!(
            (
                r[0].test_id,
                r[0].average_current,
                r[0].minimum_current,
                r[0].maximum_current
            ),
            (14, -1740, -6000, -400)
        );
        assert_eq!(r[0].start_vbat_mv, 3874);
        // out of order: part 2 without 0 and 1 yields nothing, part 0 restarts
        assert!(hardware_test_results([&p2[..], &p1[..]]).is_empty());
        assert_eq!(
            hardware_test_results([&p0[..], &p1[..], &p0[..], &p1[..], &p2[..]]).len(),
            1
        );
        // field test framing
        assert_eq!(decode(&[0x2a, 0, 14]).unwrap()["number_of_hw_tests"], 14);
        let v = decode(&[0x2a, 2, 3, 11, 0]).unwrap();
        assert_eq!(
            (v["test_name"].as_str(), v["hw_test_result_code"].as_u64()),
            (Some("pin_adc_check"), Some(0))
        );
        assert!(decode(&[0x2a, 4, 0, 0, 0]).is_none());
        assert!(decode(&[0x2a, 2, 3, 11]).is_none());
        // pin checks and dcir
        let v = decode(&hex::decode("2d0500000000ff0100ffff0001").unwrap()).unwrap();
        assert_eq!(v["adc_results_mv"], json!([0, 511, -256, 255]));
        assert_eq!(
            decode(&[0x2e, 12, 2, 11, 3, 5, 0]).unwrap()["adc_result_mv"],
            5
        );
        let mut d = vec![0x32];
        for x in [297u16, 3889, 3871, 3888, 5900, 4000] {
            d.extend(x.to_le_bytes());
        }
        assert_eq!(decode(&d).unwrap()["battery_dcir_resistance"], 297);
        let mut d = vec![0x34];
        for x in [5916u16, 19, 44, 2760] {
            d.extend(x.to_le_bytes());
        }
        assert_eq!(decode(&d).unwrap()["gauge_soc_percent_at_start"], 44);
        assert_eq!(
            decode(&hex::decode("2200b0270000").unwrap()).unwrap()["oldest_timestamp_ds"],
            10160
        );
        assert_eq!(hardware_test_name(14), Some("battery_dcir"));
        assert!(hardware_test_name(40).is_none());
    }

    #[test]
    fn stack_and_bonds() {
        let v = decode(&[0x2b, 9, 0, 49, 0, 40, 0, 81, 0, 0x80, 0x51, 1, 0]).unwrap();
        assert_eq!(v["cm0p_stack_max_usage"], 900);
        assert_eq!(v["cm4_stack_size"], 8100);
        assert_eq!(v["measurement_duration_s"], 86_400);
        let v = decode(&[0x19, 0x10, 0xff, 0xff, 1, 0, 0, 0, 0]).unwrap();
        assert_eq!(
            (
                v["handle_to_keep"].as_u64(),
                v["number_of_devices"].as_u64()
            ),
            (Some(255), Some(1))
        );
        let v = decode(&[0x18, 0, 0, 0, 0, 0, 0x93]).unwrap();
        assert_eq!(v["bonded"], 0x93);
    }
}
