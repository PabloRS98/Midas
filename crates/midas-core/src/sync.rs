use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::Result;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncChange {
    pub id: i64,
    pub device_id: String,
    pub entity_type: String,
    pub entity_id: i64,
    pub action: String, // "upsert" | "delete"
    pub payload_json: String,
    pub ts: String,
}

/// Append a differential sync change event to `sync_changelog`.
pub fn record_change(
    conn: &Connection,
    device_id: &str,
    entity_type: &str,
    entity_id: i64,
    action: &str,
    payload: &serde_json::Value,
) -> Result<i64> {
    let payload_json = serde_json::to_string(payload)?;
    conn.execute(
        "INSERT INTO sync_changelog (device_id, entity_type, entity_id, action, payload_json)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![device_id, entity_type, entity_id, action, payload_json],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Fetch all changelog entries with `id > since_id` (ordered ascending).
pub fn changes_since(conn: &Connection, since_id: i64) -> Result<Vec<SyncChange>> {
    let mut stmt = conn.prepare(
        "SELECT id, device_id, entity_type, entity_id, action, payload_json, ts
         FROM sync_changelog WHERE id > ?1 ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([since_id], |r| {
        Ok(SyncChange {
            id: r.get(0)?,
            device_id: r.get(1)?,
            entity_type: r.get(2)?,
            entity_id: r.get(3)?,
            action: r.get(4)?,
            payload_json: r.get(5)?,
            ts: r.get(6)?,
        })
    })?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

/// Apply remote `SyncChange` entries into the local changelog (idempotent by `(device_id, entity_type, entity_id, ts)`).
pub fn ingest_remote_changes(conn: &Connection, changes: &[SyncChange]) -> Result<usize> {
    let mut applied = 0usize;
    for c in changes {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM sync_changelog WHERE device_id = ?1 AND entity_type = ?2 AND entity_id = ?3 AND ts = ?4",
            params![c.device_id, c.entity_type, c.entity_id, c.ts],
            |r| r.get(0),
        )?;
        if exists == 0 {
            conn.execute(
                "INSERT INTO sync_changelog (device_id, entity_type, entity_id, action, payload_json, ts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![c.device_id, c.entity_type, c.entity_id, c.action, c.payload_json, c.ts],
            )?;
            applied += 1;
        }
    }
    Ok(applied)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_in_memory;
    use crate::migrations::migrate;

    #[test]
    fn changelog_records_queries_and_ingests_idempotently() {
        let mut c1 = open_in_memory().unwrap();
        let mut c2 = open_in_memory().unwrap();
        migrate(&mut c1, None).unwrap();
        migrate(&mut c2, None).unwrap();

        let id = record_change(
            &c1,
            "dev-a",
            "transaction",
            10,
            "upsert",
            &serde_json::json!({"ok": true}),
        )
        .unwrap();
        assert!(id > 0);
        let diff = changes_since(&c1, 0).unwrap();
        assert_eq!(diff.len(), 1);
        assert_eq!(ingest_remote_changes(&c2, &diff).unwrap(), 1);
        assert_eq!(ingest_remote_changes(&c2, &diff).unwrap(), 0);
    }
}
