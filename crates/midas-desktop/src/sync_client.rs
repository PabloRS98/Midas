use midas_core::sync::{SyncChange, changes_since, ingest_remote_changes};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

/// Summary of a completed differential sync round-trip.
#[allow(dead_code)]
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SyncReport {
    pub pulled: usize,
    pub applied_local: usize,
    pub pushed: usize,
    pub applied_remote: usize,
    pub last_remote_id: i64,
    pub last_local_id: i64,
}

#[derive(Debug, Deserialize)]
struct ChangesResponse {
    changes: Vec<SyncChange>,
    #[serde(default)]
    last_id: i64,
}

#[derive(Debug, Serialize)]
struct ApplyRequest<'a> {
    changes: &'a [SyncChange],
}

#[derive(Debug, Deserialize)]
struct ApplyResponse {
    applied: usize,
}

/// HTTP client for differential Docker <-> Desktop sync via `/api/sync/*`.
#[derive(Debug, Clone)]
pub struct SyncClient {
    base_url: String,
    sync_token: Option<String>,
    http: reqwest::Client,
}

impl SyncClient {
    pub fn new(base_url: impl Into<String>, sync_token: Option<String>) -> Self {
        let base_url = base_url.into().trim().trim_end_matches('/').to_string();
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(15))
            .user_agent(concat!("midas-desktop/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        Self {
            base_url,
            sync_token,
            http,
        }
    }

    #[allow(dead_code)]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn apply_auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if let Some(tok) = self.sync_token.as_deref().filter(|s| !s.trim().is_empty()) {
            req.header("X-Sync-Token", tok.trim())
        } else {
            req
        }
    }

    /// Pull differential changelog entries created after `since_id` on the remote server.
    pub async fn pull_changes(&self, since_id: i64) -> Result<(Vec<SyncChange>, i64), String> {
        let url = format!("{}/api/sync/changes?since={since_id}", self.base_url);
        let resp = self
            .apply_auth(self.http.get(&url))
            .send()
            .await
            .map_err(|e| format!("sync pull failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("sync pull returned HTTP {}", resp.status()));
        }
        let body: ChangesResponse = resp
            .json()
            .await
            .map_err(|e| format!("invalid sync pull JSON: {e}"))?;
        Ok((body.changes, body.last_id.max(since_id)))
    }

    /// Push local differential changelog entries to the remote server.
    pub async fn push_changes(&self, changes: &[SyncChange]) -> Result<usize, String> {
        if changes.is_empty() {
            return Ok(0);
        }
        let url = format!("{}/api/sync/apply", self.base_url);
        let resp = self
            .apply_auth(self.http.post(&url).json(&ApplyRequest { changes }))
            .send()
            .await
            .map_err(|e| format!("sync push failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("sync push returned HTTP {}", resp.status()));
        }
        let body: ApplyResponse = resp
            .json()
            .await
            .map_err(|e| format!("invalid sync push JSON: {e}"))?;
        Ok(body.applied)
    }

    /// Execute a full pull-then-push differential sync round-trip against `conn`.
    #[allow(dead_code)]
    pub async fn sync_roundtrip(
        &self,
        conn: &Connection,
        last_remote_id: i64,
        last_local_id: i64,
    ) -> Result<SyncReport, String> {
        let (remote_changes, new_remote_id) = self.pull_changes(last_remote_id).await?;
        let applied_local = if remote_changes.is_empty() {
            0
        } else {
            ingest_remote_changes(conn, &remote_changes)
                .map_err(|e| format!("local sync ingest failed: {e}"))?
        };

        let local_changes = changes_since(conn, last_local_id)
            .map_err(|e| format!("reading local changelog failed: {e}"))?;
        let pushed = local_changes.len();
        let new_local_id = local_changes.last().map(|c| c.id).unwrap_or(last_local_id);
        let applied_remote = self.push_changes(&local_changes).await?;

        Ok(SyncReport {
            pulled: remote_changes.len(),
            applied_local,
            pushed,
            applied_remote,
            last_remote_id: new_remote_id,
            last_local_id: new_local_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_client_trims_trailing_slash() {
        let client = SyncClient::new("https://example.com/midas///", Some("tok".into()));
        assert_eq!(client.base_url(), "https://example.com/midas");
    }

    #[test]
    fn default_sync_report_is_zeroed() {
        let r = SyncReport::default();
        assert_eq!(r.pulled, 0);
        assert_eq!(r.pushed, 0);
        assert_eq!(r.applied_local, 0);
        assert_eq!(r.applied_remote, 0);
    }
}
