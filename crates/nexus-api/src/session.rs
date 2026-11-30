//! Session Guard: the reason an engine crash does not wipe the agent's context.
//!
//! Before every upstream request the *full* message array is written to SQLite.
//! After a restart the proxy can therefore hand the client (or itself) the last
//! transcript, including the system prompt, instead of starting blank. Writes are
//! deliberately synchronous: a few hundred microseconds of SQLite is worth far
//! more than a lost turn.

use std::path::Path;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Turn {
    pub id: i64,
    pub session_id: String,
    pub created_at: i64,
    pub model: String,
    pub messages: Vec<Value>,
    pub assistant: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSummary {
    pub session_id: String,
    pub model: String,
    pub updated_at: i64,
    pub turns: i64,
    pub messages: i64,
    pub preview: String,
}

pub struct SessionStore {
    conn: Mutex<Connection>,
}

impl SessionStore {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let conn = Connection::open(path)?;
        Self::init(&conn)?;
        Ok(SessionStore {
            conn: Mutex::new(conn),
        })
    }

    pub fn in_memory() -> rusqlite::Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(&conn)?;
        Ok(SessionStore {
            conn: Mutex::new(conn),
        })
    }

    fn init(conn: &Connection) -> rusqlite::Result<()> {
        conn.pragma_update(None, "journal_mode", "WAL").ok();
        conn.pragma_update(None, "synchronous", "NORMAL").ok();
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS turns (
                 id          INTEGER PRIMARY KEY AUTOINCREMENT,
                 session_id  TEXT NOT NULL,
                 created_at  INTEGER NOT NULL,
                 model       TEXT NOT NULL,
                 messages    TEXT NOT NULL,
                 assistant   TEXT,
                 status      TEXT NOT NULL DEFAULT 'pending'
             );
             CREATE INDEX IF NOT EXISTS idx_turns_session ON turns(session_id, id DESC);
             CREATE INDEX IF NOT EXISTS idx_turns_created ON turns(created_at);",
        )
    }

    /// Persist the request before it is forwarded. Returns the turn id.
    pub fn begin(
        &self,
        session_id: &str,
        model: &str,
        messages: &[Value],
    ) -> rusqlite::Result<i64> {
        let conn = self.conn.lock().expect("session mutex poisoned");
        let encoded = serde_json::to_string(messages).unwrap_or_else(|_| "[]".into());
        conn.execute(
            "INSERT INTO turns (session_id, created_at, model, messages, status) VALUES (?1, ?2, ?3, ?4, 'pending')",
            params![session_id, now_unix() as i64, model, encoded],
        )?;
        Ok(conn.last_insert_rowid())
    }

    pub fn complete(&self, id: i64, assistant: Option<&str>, status: &str) -> rusqlite::Result<()> {
        let conn = self.conn.lock().expect("session mutex poisoned");
        conn.execute(
            "UPDATE turns SET assistant = ?2, status = ?3 WHERE id = ?1",
            params![id, assistant, status],
        )?;
        Ok(())
    }

    pub fn append_assistant(&self, id: i64, text: &str) -> rusqlite::Result<()> {
        let conn = self.conn.lock().expect("session mutex poisoned");
        conn.execute(
            "UPDATE turns SET assistant = COALESCE(assistant, '') || ?2 WHERE id = ?1",
            params![id, text],
        )?;
        Ok(())
    }

    pub fn last_turn(&self, session_id: &str) -> rusqlite::Result<Option<Turn>> {
        let conn = self.conn.lock().expect("session mutex poisoned");
        conn.query_row(
            "SELECT id, session_id, created_at, model, messages, assistant, status
             FROM turns WHERE session_id = ?1 ORDER BY id DESC LIMIT 1",
            params![session_id],
            row_to_turn,
        )
        .optional()
    }

    /// The messages to replay: every system message plus the last `max_messages`
    /// conversational ones. This is what keeps the agent coherent across a crash.
    pub fn replay(&self, session_id: &str, max_messages: usize) -> rusqlite::Result<Vec<Value>> {
        let Some(turn) = self.last_turn(session_id)? else {
            return Ok(Vec::new());
        };
        let mut messages = turn.messages;
        if let Some(assistant) = turn.assistant.filter(|a| !a.trim().is_empty()) {
            messages.push(serde_json::json!({"role": "assistant", "content": assistant}));
        }
        Ok(trim_to_replay(messages, max_messages))
    }

    pub fn list(&self, limit: usize) -> rusqlite::Result<Vec<SessionSummary>> {
        let conn = self.conn.lock().expect("session mutex poisoned");
        let mut stmt = conn.prepare(
            "SELECT session_id,
                    (SELECT model FROM turns t2 WHERE t2.session_id = t.session_id ORDER BY id DESC LIMIT 1),
                    MAX(created_at),
                    COUNT(*),
                    (SELECT messages FROM turns t3 WHERE t3.session_id = t.session_id ORDER BY id DESC LIMIT 1),
                    (SELECT assistant FROM turns t4 WHERE t4.session_id = t.session_id ORDER BY id DESC LIMIT 1)
             FROM turns t GROUP BY session_id ORDER BY MAX(created_at) DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |row| {
            let messages_json: String = row.get(4)?;
            let assistant: Option<String> = row.get(5)?;
            let count: i64 = row.get(3)?;
            Ok(SessionSummary {
                session_id: row.get(0)?,
                model: row.get(1)?,
                updated_at: row.get(2)?,
                turns: count,
                messages: parse_messages(&messages_json).len() as i64,
                preview: assistant
                    .or_else(|| {
                        parse_messages(&messages_json)
                            .last()
                            .and_then(|m| m.get("content"))
                            .and_then(|c| c.as_str())
                            .map(str::to_string)
                    })
                    .unwrap_or_default()
                    .chars()
                    .take(160)
                    .collect(),
            })
        })?;
        rows.collect()
    }

    pub fn delete(&self, session_id: &str) -> rusqlite::Result<usize> {
        let conn = self.conn.lock().expect("session mutex poisoned");
        let n = conn.execute(
            "DELETE FROM turns WHERE session_id = ?1",
            params![session_id],
        )?;
        Ok(n)
    }

    /// Keep the database from growing without bound. Called at startup.
    pub fn purge_older_than_days(&self, days: u32) -> rusqlite::Result<usize> {
        let cutoff = now_unix().saturating_sub(days as u64 * 86_400) as i64;
        let conn = self.conn.lock().expect("session mutex poisoned");
        let n = conn.execute("DELETE FROM turns WHERE created_at < ?1", params![cutoff])?;
        Ok(n)
    }

    pub fn turn_count(&self) -> rusqlite::Result<i64> {
        let conn = self.conn.lock().expect("session mutex poisoned");
        conn.query_row("SELECT COUNT(*) FROM turns", [], |r| r.get(0))
    }
}

fn row_to_turn(row: &rusqlite::Row<'_>) -> rusqlite::Result<Turn> {
    let messages_json: String = row.get(4)?;
    Ok(Turn {
        id: row.get(0)?,
        session_id: row.get(1)?,
        created_at: row.get(2)?,
        model: row.get(3)?,
        messages: parse_messages(&messages_json),
        assistant: row.get(5)?,
        status: row.get(6)?,
    })
}

fn parse_messages(raw: &str) -> Vec<Value> {
    serde_json::from_str::<Vec<Value>>(raw).unwrap_or_default()
}

/// Keep all system messages, then the tail of the conversation.
pub fn trim_to_replay(messages: Vec<Value>, max_messages: usize) -> Vec<Value> {
    if max_messages == 0 || messages.len() <= max_messages {
        return messages;
    }
    let (system, rest): (Vec<Value>, Vec<Value>) = messages
        .into_iter()
        .partition(|m| m.get("role").and_then(|r| r.as_str()) == Some("system"));
    let keep = max_messages.saturating_sub(system.len()).max(1);
    let start = rest.len().saturating_sub(keep);
    let mut out = system;
    out.extend(rest.into_iter().skip(start));
    out
}

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn store() -> SessionStore {
        SessionStore::in_memory().unwrap()
    }

    #[test]
    fn persists_before_the_request_and_replays_it() {
        let s = store();
        let msgs = vec![
            json!({"role": "system", "content": "you are a coding agent"}),
            json!({"role": "user", "content": "refactor the parser"}),
        ];
        let id = s.begin("s1", "gpt-oss-20b", &msgs).unwrap();
        s.complete(id, Some("On it."), "ok").unwrap();

        let replay = s.replay("s1", 20).unwrap();
        assert_eq!(replay.len(), 3);
        assert_eq!(replay[0]["role"], "system");
        assert_eq!(replay[2]["content"], "On it.");
    }

    #[test]
    fn pending_turns_are_replayable_after_a_crash() {
        let s = store();
        let msgs = vec![
            json!({"role": "system", "content": "sys"}),
            json!({"role": "user", "content": "third turn"}),
        ];
        // No complete(): simulates the engine dying mid-stream.
        s.begin("crashy", "gpt-oss-20b", &msgs).unwrap();
        let replay = s.replay("crashy", 20).unwrap();
        assert_eq!(replay.len(), 2, "the request itself must survive");
        assert_eq!(replay[1]["content"], "third turn");
    }

    #[test]
    fn replay_keeps_system_prompt_and_tail() {
        let mut msgs = vec![json!({"role": "system", "content": "sys"})];
        for i in 0..40 {
            msgs.push(json!({"role": "user", "content": format!("m{i}")}));
        }
        let trimmed = trim_to_replay(msgs, 20);
        assert_eq!(trimmed.len(), 20);
        assert_eq!(trimmed[0]["role"], "system");
        assert_eq!(trimmed.last().unwrap()["content"], "m39");
    }

    #[test]
    fn lists_sessions_with_preview() {
        let s = store();
        s.begin("a", "m", &[json!({"role":"user","content":"hi"})])
            .unwrap();
        let id = s
            .begin("b", "m", &[json!({"role":"user","content":"hello there"})])
            .unwrap();
        s.complete(id, Some("general kenobi"), "ok").unwrap();
        let list = s.list(10).unwrap();
        assert_eq!(list.len(), 2);
        assert!(list.iter().any(|x| x.preview.contains("general kenobi")));
    }

    #[test]
    fn delete_removes_the_session() {
        let s = store();
        s.begin("gone", "m", &[]).unwrap();
        assert_eq!(s.delete("gone").unwrap(), 1);
        assert!(s.replay("gone", 20).unwrap().is_empty());
    }

    #[test]
    fn purge_drops_only_old_turns() {
        let s = store();
        let id = s.begin("old", "m", &[]).unwrap();
        // Backdate it to 40 days ago.
        {
            let conn = s.conn.lock().unwrap();
            conn.execute(
                "UPDATE turns SET created_at = created_at - 40*86400 WHERE id = ?1",
                params![id],
            )
            .unwrap();
        }
        s.begin("new", "m", &[]).unwrap();
        assert_eq!(s.purge_older_than_days(30).unwrap(), 1);
        assert_eq!(s.turn_count().unwrap(), 1);
    }
}
