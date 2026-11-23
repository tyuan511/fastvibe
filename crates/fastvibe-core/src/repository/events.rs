//! Read the existing append-only event journal, including protocol extensions
//! for which a driver has no dedicated conversation element yet.
use super::*;

pub struct RecordedEvent {
    pub sequence: i64,
    pub event: AgentEvent,
}

impl Repository {
    /// Newest first. Exclusive cursors keep older pages stable while a run
    /// appends new events. Both queries are scoped to the selected session.
    pub fn recorded_events(
        &self,
        session: Uuid,
        after: i64,
        before: i64,
        limit: usize,
    ) -> Result<Vec<RecordedEvent>> {
        ensure!((1..=100).contains(&limit), "Invalid event page size");
        let mut query = self.db.prepare_cached(
            "SELECT e.seq,e.payload FROM events e JOIN runs r ON r.id=e.run_id
             WHERE r.session_id=? AND e.seq>? AND e.seq<? ORDER BY e.seq DESC LIMIT ?",
        )?;
        let rows = query.query_map(
            params![session.to_string(), after, before, limit as i64],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )?;
        rows.map(|row| {
            let (sequence, payload) = row?;
            Ok(RecordedEvent {
                sequence,
                event: serde_json::from_str(&payload)?,
            })
        })
        .collect()
    }
}
