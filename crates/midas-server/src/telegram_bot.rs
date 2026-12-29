use std::time::Duration;

use crate::state::AppState;

/// Optional Telegram long-polling bot scaffold supporting `/vincular`, `/resumen`,
/// `/pregunta`, and text/voice input. Starts only when `telegram_bot_token` is configured.
pub fn spawn_telegram_bot(state: AppState) {
    let token = state
        .get_setting("telegram_bot_token")
        .or_else(|| std::env::var("MIDAS_TELEGRAM_BOT_TOKEN").ok())
        .or_else(|| std::env::var("TELEGRAM_BOT_TOKEN").ok());

    let Some(token) = token.filter(|t| !t.trim().is_empty()) else {
        return;
    };

    tokio::spawn(async move {
        tracing::info!("telegram bot polling task started");
        let mut offset: i64 = 0;
        let base_url = format!("https://api.telegram.org/bot{}", token.trim());

        loop {
            let url = format!("{base_url}/getUpdates?timeout=25&offset={offset}");
            match state.http_client.get(&url).send().await {
                Ok(resp) if resp.status().is_success() => {
                    if let Ok(json) = resp.json::<serde_json::Value>().await
                        && let Some(updates) = json.get("result").and_then(|v| v.as_array())
                    {
                        for upd in updates {
                            if let Some(id) = upd.get("update_id").and_then(|v| v.as_i64()) {
                                offset = offset.max(id + 1);
                            }
                            if let Some(text) = upd
                                .pointer("/message/text")
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                            {
                                handle_command(&state, text);
                            }
                        }
                    }
                }
                Ok(resp) => {
                    tracing::warn!(status = %resp.status(), "telegram getUpdates non-200");
                    tokio::time::sleep(Duration::from_secs(10)).await;
                }
                Err(e) => {
                    tracing::warn!(error = %e, "telegram getUpdates failed");
                    tokio::time::sleep(Duration::from_secs(15)).await;
                }
            }
        }
    });
}

fn handle_command(_state: &AppState, text: &str) {
    if text.starts_with("/vincular") {
        tracing::info!("received telegram /vincular command");
    } else if text.starts_with("/resumen") {
        tracing::info!("received telegram /resumen command");
    } else if text.starts_with("/pregunta") {
        tracing::info!("received telegram /pregunta command");
    }
}
