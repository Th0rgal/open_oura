//! The ring clock read from the database.
use std::path::Path;

use oura_protocol::ring_clock::{Epoch, RingClock};
use rusqlite::{Connection, OpenFlags};

/// The clock of [`RingClock::from_events`] over `Store::decoded_events`, read from the database
/// directly: the same rows in the same order, with the phone anchors merged after the events of
/// equal capture time, but with JSON only for the time syncs, the one field the clock reads.
/// For callers that need only the clock (a full read moves every event's JSON).
pub fn ring_clock(db: &Path) -> Option<RingClock> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    let has_anchors = conn
        .query_row("SELECT 1 FROM sqlite_master WHERE type='view' AND name='events_with_anchors'", [], |_| Ok(()))
        .is_ok();
    let mut anchors: Vec<(i64, String, i64)> = Vec::new();
    if has_anchors {
        let mut stmt = conn
            .prepare("SELECT ring_timestamp, '{\"unix_time\":' || unix_time || ',\"source\":\"phone\"}', captured_unix FROM phone_anchors ORDER BY captured_unix, id")
            .ok()?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok()?;
        for row in rows {
            anchors.push(row.ok()?);
        }
    }
    let mut anchors = anchors.into_iter().peekable();
    let mut epochs: Vec<Epoch> = Vec::new();
    let mut stmt = conn
        .prepare(
            "SELECT ring_timestamp, tag, CASE WHEN tag IN (66, 133) THEN decoded_json END, captured_unix FROM events \
             WHERE decoded_json IS NOT NULL OR (tag = 65 AND LENGTH(body) >= 14) ORDER BY captured_unix, id",
        )
        .ok()?;
    let mut rows = stmt.query([]).ok()?;
    while let Some(r) = rows.next().ok()? {
        let (ds, tag, json, captured): (i64, i64, Option<String>, i64) =
            (r.get(0).ok()?, r.get(1).ok()?, r.get(2).ok()?, r.get(3).ok()?);
        while anchors.peek().is_some_and(|a| a.2 < captured) {
            let (a_ds, a_json, a_cu) = anchors.next().unwrap();
            RingClock::add_event(&mut epochs, a_ds, 0x42, &a_json, a_cu);
        }
        RingClock::add_event(&mut epochs, ds, tag as u8, json.as_deref().unwrap_or(""), captured);
    }
    for (a_ds, a_json, a_cu) in anchors {
        RingClock::add_event(&mut epochs, a_ds, 0x42, &a_json, a_cu);
    }
    Some(RingClock::from_epochs(epochs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    #[test]
    fn clock_from_the_database_matches_the_full_read() {
        use oura_protocol::events::RingEvent;
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("oura-clock-from-db-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("oura.db");
        let _ = std::fs::remove_file(&db);
        {
            let store = Store::open(db.to_str().unwrap()).unwrap();
            let push = |tag: u8, name: &'static str, ds: u32, decoded: serde_json::Value| {
                let event = RingEvent { tag, name, timestamp: ds, body: vec![0], decoded: Some(decoded) };
                store.insert_event("S1", &event).unwrap();
            };
            push(0x42, "time_sync", 1_000, json!({ "unix_time": 1_790_000_000 }));
            push(0x80, "green_ibi_quality_event", 40_000, json!({ "hr_bpm": [60] }));
            // a reboot: the counter starts again and gets its own time sync
            push(0x41, "ring_start", 50, json!({}));
            push(0x42, "time_sync", 100, json!({ "unix_time": 1_790_010_000 }));
            push(0x80, "green_ibi_quality_event", 9_000, json!({ "hr_bpm": [61] }));
        }
        let store = Store::open_read_only(db.to_str().unwrap()).unwrap();
        let events = store.decoded_events().unwrap();
        let full = RingClock::from_events(&events);
        let light = ring_clock(&db).unwrap();
        for (ds, _, _, cu) in &events {
            assert_eq!(full.unix_s(*ds, *cu).to_bits(), light.unix_s(*ds, *cu).to_bits());
            assert_eq!(full.dated_unix_s(*ds, *cu), light.dated_unix_s(*ds, *cu));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
