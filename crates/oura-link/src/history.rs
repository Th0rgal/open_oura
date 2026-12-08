//! Pure history-batch decoding, kept separate from transport/checkpoint orchestration.

use crate::error::{Error, Result};
use oura_protocol::events::{
    EventBatchSummary, ExtEventBatchSummary, ExtEventEnvelopeParser, RingEvent,
};
use oura_protocol::protocol::{self, Packet};

#[derive(Debug)]
pub(crate) struct HistoryBatch {
    pub events: Vec<RingEvent>,
    pub bytes_left: u32,
}

/// Result of validating a decoded batch against the checkpoint that requested it.
///
/// Keeping this decision in the pure history layer prevents malformed transport
/// envelopes from leaking into storage or cursor orchestration.
#[derive(Debug)]
pub(crate) struct ValidatedHistoryBatch {
    pub events: Vec<RingEvent>,
    pub bytes_left: u32,
    pub next_cursor: u32,
    pub rejected_events: u32,
    /// Events older than the requested cursor: already stored by an earlier pass.
    pub replayed_events: u32,
}

impl ValidatedHistoryBatch {
    pub fn progressed(&self, previous_cursor: u32) -> bool {
        !self.events.is_empty() && self.next_cursor > previous_cursor
    }
}

// A retained history batch may legitimately jump over quiet periods, but never by
// years. Corrupt/misaligned extended envelopes otherwise poison the persisted cursor
// with a near-u32::MAX timestamp and force every later sync to replay from zero.
const MAX_CURSOR_ADVANCE_DS: u32 = 180 * 24 * 60 * 60 * 10;
// No ring runs for 5 continuous years without resetting its decisecond counter
// (~1.58e9 ds). Rejecting timestamps above this ceiling at cursor 0 prevents a
// single-event corrupt batch (e.g. 3_970_646_416 ≈ 12.6 years) from poisoning
// the initial cursor.
const MAX_PLAUSIBLE_RING_DS: u32 = 5 * 365 * 24 * 60 * 60 * 10;

pub(crate) fn validate_batch(batch: HistoryBatch, batch_start: u32) -> ValidatedHistoryBatch {
    let bytes_left = batch.bytes_left;
    let mut max_timestamp = batch_start;
    let mut rejected_events = 0;
    let mut replayed_events = 0;
    // At cursor 0 there is no reference point and a ring past 180 days of uptime
    // has every event beyond `batch_start + 180 days`. Anchor to the earliest
    // plausible timestamp consistent with the batch's median so both a corrupt
    // high AND a corrupt low single-event outlier (as well as an all-corrupt
    // high batch) are rejected without wedging or poisoning the cursor.
    let mut anchor: Option<u32> = if batch_start != 0 {
        Some(batch_start)
    } else {
        let mut ts: Vec<u32> = batch
            .events
            .iter()
            .map(|e| e.timestamp)
            .filter(|&t| t <= MAX_PLAUSIBLE_RING_DS)
            .collect();
        if ts.is_empty() {
            None
        } else {
            ts.sort_unstable();
            let median = ts[ts.len() / 2];
            ts.into_iter()
                .find(|&t| median.saturating_sub(t) <= MAX_CURSOR_ADVANCE_DS)
        }
    };
    let min_allowed_cursor_zero = if batch_start == 0 { anchor } else { None };
    let events = batch
        .events
        .into_iter()
        .filter(|event| {
            // Gen 3 Horizon fw 3.4.3 answers a cursor past its newest event with
            // its last few events again instead of an empty batch. Treating them
            // as progress bumped the cursor by 1 ds per pass and never drained.
            if event.timestamp < batch_start {
                replayed_events += 1;
                return false;
            }
            if batch_start == 0 && event.timestamp > MAX_PLAUSIBLE_RING_DS {
                rejected_events += 1;
                return false;
            }
            if min_allowed_cursor_zero.is_some_and(|min_t| event.timestamp < min_t) {
                rejected_events += 1;
                return false;
            }
            match anchor {
                Some(a) if event.timestamp > a.saturating_add(MAX_CURSOR_ADVANCE_DS) => {
                    rejected_events += 1;
                    false
                }
                _ => {
                    anchor = Some(anchor.map_or(event.timestamp, |a| a.max(event.timestamp)));
                    max_timestamp = max_timestamp.max(event.timestamp);
                    true
                }
            }
        })
        .collect::<Vec<_>>();

    let next_cursor = if events.is_empty() {
        batch_start
    } else {
        max_timestamp.saturating_add(1)
    };
    ValidatedHistoryBatch {
        events,
        bytes_left,
        next_cursor,
        rejected_events,
        replayed_events,
    }
}

pub(crate) fn decode_batch(packets: &[Packet]) -> Result<HistoryBatch> {
    let mut bytes_left = None;
    let mut result_code = None;
    let mut events = Vec::new();
    let mut envelopes = ExtEventEnvelopeParser::default();

    for packet in packets {
        if packet.tag == 0x11 {
            bytes_left = EventBatchSummary::parse(packet).map(|s| s.bytes_left);
        } else if packet.tag == 0x2f && packet.payload.first() == Some(&0x42) {
            if let Some(summary) = ExtEventBatchSummary::parse(packet) {
                bytes_left = Some(summary.bytes_left);
                result_code = Some(summary.result_code);
            }
        } else if packet.tag == 0x2f && packet.payload.first() == Some(&0x43) {
            events.extend(
                envelopes
                    .push_packet(packet)
                    .into_iter()
                    .filter(|p| p.tag >= protocol::HISTORY_EVENT_PREFIX)
                    .map(|p| RingEvent::from_packet(&p)),
            );
        } else if packet.tag >= protocol::HISTORY_EVENT_PREFIX {
            events.push(RingEvent::from_packet(packet));
        }
    }

    let Some(bytes_left) = bytes_left else {
        return Err(Error::Protocol(format!(
            "event batch ended without a summary packet ({} packet(s) received)",
            packets.len()
        )));
    };
    if let Some(code) = result_code.filter(|&code| code != 0) {
        return Err(Error::Protocol(format!(
            "extended history request failed with result code 0x{code:02x}"
        )));
    }
    Ok(HistoryBatch { events, bytes_left })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(hex_string: &str) -> Packet {
        Packet::parse(&hex::decode(hex_string).unwrap()).unwrap()
    }

    #[test]
    fn decodes_legacy_event_and_summary() {
        let batch =
            decode_batch(&[packet("43086400000074657374"), packet("1106000000000000")]).unwrap();
        assert_eq!(batch.events.len(), 1);
        assert_eq!(batch.events[0].timestamp, 100);
        assert_eq!(batch.bytes_left, 0);
    }

    #[test]
    fn decodes_extended_envelope_and_summary() {
        let batch = decode_batch(&[
            packet("2f09430600aa430364bbcc"),
            packet("2f0a42010000000000000000"),
        ])
        .unwrap();
        assert_eq!(batch.events.len(), 1);
        assert_eq!(batch.events[0].timestamp, 1);
        assert_eq!(batch.events[0].body, [0xbb, 0xcc]);
        assert_eq!(batch.bytes_left, 0);
    }

    #[test]
    fn rejects_unterminated_batch() {
        let error = decode_batch(&[packet("43086400000074657374")]).unwrap_err();
        assert!(error.to_string().contains("without a summary"));
    }

    #[test]
    fn rejects_extended_result_code_from_ios_sync_vector() {
        // Exact terminal frame from the 2026-07-11 iOS sync. 0xff is a rejected
        // request, not a successful empty batch, even though bytes_left is zero.
        let error = decode_batch(&[packet("2f0a420000000000000000ff")]).unwrap_err();
        assert!(error.to_string().contains("result code 0xff"));
    }

    #[test]
    fn rejects_cursor_poison_from_physical_ring_5_vector() {
        // Exact tail records extracted from a physical Ring 5 drain on 2026-07-11.
        // The first record is the last well-formed event; the remaining six came
        // from misaligned extended envelopes and contained fragments of later events.
        let batch_start = 6_906_561;
        let records = [
            (0x7e, 6_906_620),
            (0xd1, 2_390_248_269),
            (0x8c, 3_970_646_416),
            (0x46, 3_970_646_462),
            (0x60, 3_970_646_516),
            (0x45, 3_970_646_537),
            (0x61, 3_970_646_538),
        ];
        let batch = HistoryBatch {
            events: records
                .into_iter()
                .map(|(tag, timestamp)| RingEvent {
                    tag,
                    name: oura_protocol::events::event_name(tag),
                    timestamp,
                    body: Vec::new(),
                    decoded: None,
                })
                .collect(),
            bytes_left: 0,
        };

        let validated = validate_batch(batch, batch_start);

        assert_eq!(validated.events.len(), 1);
        assert_eq!(validated.events[0].tag, 0x7e);
        assert_eq!(validated.next_cursor, 6_906_621);
        assert_eq!(validated.rejected_events, 6);
        assert!(validated.progressed(batch_start));
    }

    fn debug_event(timestamp: u32) -> RingEvent {
        RingEvent {
            tag: 0x43,
            name: oura_protocol::events::event_name(0x43),
            timestamp,
            body: Vec::new(),
            decoded: None,
        }
    }

    #[test]
    fn replayed_tail_is_not_progress() {
        // Horizon 3.4.3 (Maxime, 2026-09-24): cursor 7_756_757 is past the newest
        // event, yet the ring re-sends its last 7 events (7_756_750..=7_756_756).
        let batch_start = 7_756_757;
        let batch = HistoryBatch {
            events: (7_756_750..batch_start).map(debug_event).collect(),
            bytes_left: 0,
        };

        let validated = validate_batch(batch, batch_start);

        assert!(validated.events.is_empty());
        assert_eq!(validated.replayed_events, 7);
        assert_eq!(validated.next_cursor, batch_start);
        assert!(!validated.progressed(batch_start));
    }

    #[test]
    fn keeps_new_events_mixed_with_a_replayed_tail() {
        let batch = HistoryBatch {
            events: vec![debug_event(99), debug_event(100), debug_event(105)],
            bytes_left: 0,
        };

        let validated = validate_batch(batch, 100);

        assert_eq!(validated.events.len(), 2);
        assert_eq!(validated.replayed_events, 1);
        assert_eq!(validated.next_cursor, 106);
        assert!(validated.progressed(100));
    }

    #[test]
    fn cursor_zero_accepts_a_batch_beyond_the_advance_limit() {
        // Counter past 180 days: every event is later than 0 + MAX_CURSOR_ADVANCE_DS.
        let first = MAX_CURSOR_ADVANCE_DS + 5_000_000;
        let batch = HistoryBatch {
            events: vec![debug_event(first), debug_event(first + 10), debug_event(first + 600)],
            bytes_left: 1000,
        };

        let validated = validate_batch(batch, 0);

        assert_eq!(validated.events.len(), 3);
        assert_eq!(validated.rejected_events, 0);
        assert_eq!(validated.next_cursor, first + 601);
        assert!(validated.progressed(0));
    }

    #[test]
    fn cursor_zero_rejects_a_corrupt_first_event_without_poisoning_the_cursor() {
        let first = MAX_CURSOR_ADVANCE_DS + 5_000_000;
        let batch = HistoryBatch {
            events: vec![
                debug_event(3_970_646_416),
                debug_event(first),
                debug_event(first + 10),
            ],
            bytes_left: 1000,
        };

        let validated = validate_batch(batch, 0);

        assert_eq!(validated.events.len(), 2);
        assert_eq!(validated.rejected_events, 1);
        assert_eq!(validated.next_cursor, first + 11);
    }

    #[test]
    fn cursor_zero_rejects_corrupt_low_outlier_without_wedging_cursor() {
        // A corrupt low timestamp among real events past 180 days is rejected
        // by the median-anchored cluster minimum instead of wedging the cursor.
        let first = MAX_CURSOR_ADVANCE_DS + 5_000_000;
        let batch = HistoryBatch {
            events: vec![debug_event(7), debug_event(first), debug_event(first + 10)],
            bytes_left: 1000,
        };

        let validated = validate_batch(batch, 0);

        assert_eq!(validated.events.len(), 2);
        assert_eq!(validated.rejected_events, 1);
        assert_eq!(validated.next_cursor, first + 11);
    }

    #[test]
    fn cursor_zero_rejects_single_corrupt_high_event_batch() {
        let batch = HistoryBatch {
            events: vec![debug_event(3_970_646_416)],
            bytes_left: 0,
        };

        let validated = validate_batch(batch, 0);

        assert!(validated.events.is_empty());
        assert_eq!(validated.rejected_events, 1);
        assert_eq!(validated.next_cursor, 0);
    }

    #[test]
    fn nonzero_cursor_still_limits_the_jump_from_the_cursor() {
        let start = 1_000;
        let batch = HistoryBatch {
            events: vec![
                debug_event(start + 10),
                debug_event(start + MAX_CURSOR_ADVANCE_DS),
                debug_event(start + MAX_CURSOR_ADVANCE_DS + 1),
            ],
            bytes_left: 0,
        };

        let validated = validate_batch(batch, start);

        // The anchor advances with accepted events, so the second event is within
        // the limit of the cursor and the third is within the limit of the second.
        assert_eq!(validated.events.len(), 3);

        let batch = HistoryBatch {
            events: vec![debug_event(start + MAX_CURSOR_ADVANCE_DS + 1)],
            bytes_left: 0,
        };
        let validated = validate_batch(batch, start);
        assert!(validated.events.is_empty());
        assert_eq!(validated.rejected_events, 1);
        assert_eq!(validated.next_cursor, start);
    }
}
