//! Event rows read straight from the database, for callers that need a few tags only.
use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::Result;

/// The decoded rows `(ring timestamp in deciseconds, tag, decoded json, captured unix)` of the
/// given `tags`, captured at or after `captured_since` when set, in the order the rows were
/// stored by id. Rows without decoded JSON are left out. Phone anchors are not included.
pub fn decoded(db: &Path, tags: &[u8], captured_since: Option<i64>) -> Result<Vec<(i64, u8, String, i64)>> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    let list = tags.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
    let since = captured_since.map_or(String::new(), |t| format!(" AND captured_unix >= {t}"));
    let mut stmt = conn.prepare(&format!(
        "SELECT ring_timestamp, tag, decoded_json, captured_unix FROM events \
         WHERE decoded_json IS NOT NULL AND tag IN ({list}){since} ORDER BY id"
    ))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)? as u8, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The raw bodies `(ring timestamp in deciseconds, body)` of one `tag`, ordered by ring timestamp
/// and then by id. Rows without a body or with an empty one are left out.
pub fn bodies(db: &Path, tag: u8) -> Result<Vec<(i64, Vec<u8>)>> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let mut stmt = conn.prepare(
        "SELECT ring_timestamp, body FROM events WHERE tag = ?1 AND body IS NOT NULL AND length(body) > 0 \
         ORDER BY ring_timestamp, id",
    )?;
    let rows = stmt
        .query_map([tag], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// The raw rows `(tag, ring timestamp in deciseconds, captured unix, body)` of the given `tags`, in
/// capture order (then by id). `captured_since` keeps the rows captured at or after that Unix time,
/// `ring_since` those with a ring timestamp at or after that value. Rows without a body are left out.
pub fn raw(db: &Path, tags: &[u8], captured_since: Option<i64>, ring_since: Option<i64>) -> Result<Vec<(u8, i64, i64, Vec<u8>)>> {
    let conn = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let list = tags.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
    let captured = captured_since.map_or(String::new(), |t| format!(" AND captured_unix >= {t}"));
    let ring = ring_since.map_or(String::new(), |t| format!(" AND ring_timestamp >= {t}"));
    let mut stmt = conn.prepare(&format!(
        "SELECT tag, ring_timestamp, captured_unix, body FROM events \
         WHERE body IS NOT NULL AND tag IN ({list}){captured}{ring} ORDER BY captured_unix, id"
    ))?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, i64>(0)? as u8, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, Vec<u8>>(3)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;
    use oura_protocol::events::RingEvent;
    use serde_json::json;

    #[test]
    fn rows_are_filtered_by_tag_and_capture_time() {
        let dir = std::env::temp_dir().join(format!("oura-rows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("oura.db");
        let _ = std::fs::remove_file(&db);
        {
            let store = Store::open(db.to_str().unwrap()).unwrap();
            let push = |tag: u8, name: &'static str, ds: u32| {
                let event = RingEvent { tag, name, timestamp: ds, body: vec![0], decoded: Some(json!({ "ds": ds })) };
                store.insert_event("S1", &event).unwrap();
            };
            push(0x5D, "hrv_event", 10);
            push(0x46, "temp_event", 20);
            push(0x5D, "hrv_event", 30);
        }
        let all = decoded(&db, &[0x5D], None).unwrap();
        assert_eq!(all.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(), vec![(10, 0x5D), (30, 0x5D)]);
        assert!(all[0].2.contains("\"ds\":10"));
        let both = decoded(&db, &[0x5D, 0x46], None).unwrap();
        assert_eq!(both.len(), 3);
        assert_eq!(both.iter().map(|r| r.0).collect::<Vec<_>>(), vec![10, 20, 30]);
        let newest = both.iter().map(|r| r.3).max().unwrap();
        assert!(decoded(&db, &[0x5D, 0x46], Some(newest + 1)).unwrap().is_empty());
        assert!(decoded(&db, &[0x46], Some(i64::MIN)).unwrap().len() == 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bodies_come_back_in_timestamp_order() {
        let dir = std::env::temp_dir().join(format!("oura-bodies-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("oura.db");
        let _ = std::fs::remove_file(&db);
        {
            let store = Store::open(db.to_str().unwrap()).unwrap();
            let push = |tag: u8, ds: u32, body: Vec<u8>| {
                let event = RingEvent { tag, name: "x", timestamp: ds, body, decoded: None };
                store.insert_event("S1", &event).unwrap();
            };
            push(0x81, 30, vec![3]);
            push(0x81, 10, vec![1, 2]);
            push(0x81, 20, vec![]);
            push(0x46, 5, vec![9]);
        }
        assert_eq!(bodies(&db, 0x81).unwrap(), vec![(10, vec![1, 2]), (30, vec![3])]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn raw_rows_are_filtered_and_ordered_by_capture() {
        let dir = std::env::temp_dir().join(format!("oura-raw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("oura.db");
        let _ = std::fs::remove_file(&db);
        {
            let store = Store::open(db.to_str().unwrap()).unwrap();
            let push = |tag: u8, ds: u32, body: Vec<u8>| {
                let event = RingEvent { tag, name: "x", timestamp: ds, body, decoded: None };
                store.insert_event("S1", &event).unwrap();
            };
            push(0x7e, 10, vec![1]);
            push(0x7f, 11, vec![2]);
            push(0x47, 12, vec![3]);
            push(0x7e, 5, vec![4]);
        }
        let all = raw(&db, &[0x7e, 0x7f], None, None).unwrap();
        assert_eq!(all.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(), vec![(0x7e, 10), (0x7f, 11), (0x7e, 5)]);
        assert_eq!(raw(&db, &[0x7e, 0x7f], None, Some(10)).unwrap().len(), 2);
        let newest = all.iter().map(|r| r.2).max().unwrap();
        assert!(raw(&db, &[0x7e], Some(newest + 1), None).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
