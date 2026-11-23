//! Keep the last measured breakdown separate from the conversation and its token ledger.
use super::*;
use crate::harness::context::{ContextReport, ContextSource};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextKey {
    pub source: ContextSource,
    pub run: Uuid,
    pub request_tokens: Option<u64>,
    pub request_window: Option<u64>,
    pub live: bool,
}

impl ContextKey {
    /// A turn ending closes the live transport. Its last reading still
    /// describes the same context when the request's accounting is unchanged.
    pub fn same_request(&self, other: &Self) -> bool {
        self.source == other.source
            && self.run == other.run
            && self.request_tokens == other.request_tokens
            && self.request_window == other.request_window
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContextSnapshot {
    pub key: ContextKey,
    pub sequence: i64,
    pub requested_ms: u64,
    pub report: ContextReport,
}

impl Repository {
    pub fn context_snapshot(&self, session: Uuid) -> Result<Option<ContextSnapshot>> {
        let payload: Option<String> = self
            .db
            .query_row(
                "SELECT payload FROM context_reports WHERE session_id=?1",
                [session.to_string()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(payload.map(|p| serde_json::from_str(&p)).transpose()?)
    }
    pub fn save_context_snapshot(&self, snapshot: &ContextSnapshot) -> Result<bool> {
        let key = &snapshot.key;
        let tx = self.immediate()?;
        let session = self.session(key.source.session)?;
        if ContextSource::of(&session).as_ref() != Some(&key.source) {
            return Ok(false);
        }
        let changed = tx.execute("INSERT INTO context_reports(session_id,seq,requested_ms,payload)
            SELECT ?1,?3,?4,?5 WHERE (SELECT id FROM runs WHERE session_id=?1 ORDER BY rowid DESC LIMIT 1)=?2
            ON CONFLICT(session_id) DO UPDATE SET seq=excluded.seq, requested_ms=excluded.requested_ms, payload=excluded.payload
            WHERE (excluded.seq,excluded.requested_ms) >= (context_reports.seq,context_reports.requested_ms)",
            params![session.id.to_string(),key.run.to_string(),snapshot.sequence,i64::try_from(snapshot.requested_ms)?,serde_json::to_string(snapshot)?])?;
        tx.commit()?;
        Ok(changed > 0)
    }
}
