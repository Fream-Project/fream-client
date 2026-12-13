use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, State};
use tokio::sync::RwLock;
use tokio::time::{sleep, Duration};
use uuid::Uuid;

use crate::library::config::{ConfigStore, ExecutorConfig, Scope};
use crate::library::run;

/// Chat as the server sends it
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    pub id: Uuid,
    pub chatters_ids: Vec<Uuid>,
}

/// Message as the server sends it
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawMessage {
    pub id: Uuid,
    pub chat_ids: Option<Vec<Uuid>>,
    pub message: serde_json::Value,
}

/// Server and token for the background sync
#[allow(non_snake_case)]
#[derive(Default, Clone)]
pub struct AuthCredentials {
    pub server_url: Option<String>,
    pub jwt_token: Option<String>,
}

/// Credentials of the background sync
pub struct SyncManagerState {
    pub credentials: Arc<RwLock<AuthCredentials>>,
}

impl SyncManagerState {
    pub fn new() -> Self {
        Self {
            credentials: Arc::new(RwLock::new(AuthCredentials::default())),
        }
    }
}

/// Stores server and token for the sync
///
/// # Arguments
/// * `server_url` - server
/// * `jwtToken` - JWT of the user
/// * `state` - sync state
///
/// # Returns
/// Ok
///
/// # Errors
/// never
#[tauri::command]
#[allow(non_snake_case)]
pub async fn set_auth_credentials(
    server_url: String,
    jwtToken: String,
    state: State<'_, SyncManagerState>,
) -> Result<(), String> {
    let mut creds = state.credentials.write().await;
    creds.server_url = Some(server_url.trim_end_matches('/').to_string());
    creds.jwt_token = Some(jwtToken);
    Ok(())
}

/// Forgets server and token
///
/// # Arguments
/// * `state` - sync state
///
/// # Returns
/// Ok
///
/// # Errors
/// never
#[tauri::command]
pub async fn clear_auth_credentials(state: State<'_, SyncManagerState>) -> Result<(), String> {
    let mut creds = state.credentials.write().await;
    creds.server_url = None;
    creds.jwt_token = None;
    Ok(())
}

/// Loads an executor from the server and stores it
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `executor_id` - id of the executor
/// * `jwt` - JWT of the user
/// * `store` - config store of the app
///
/// # Returns
/// ExecutorConfig
///
/// # Errors
/// Err when the server or saving fails
#[tauri::command]
pub async fn sync_executor_plan(
    base_path: String,
    server_url: String,
    user_id: String,
    executor_id: String,
    jwt: String,
    store: tauri::State<'_, ConfigStore>,
) -> Result<ExecutorConfig, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let exec_id = executor_id.trim().to_string();

    let mut fetched = run::fetch_executor_from_server(&server_url, Some(&jwt), &exec_id)
        .await
        .ok_or_else(|| format!("Executor '{}' not found on server", exec_id))?;

    fetched.id = exec_id;
    fetched.is_local_override = false;
    store.upsert_executor(&scope, fetched.clone())?;
    Ok(fetched)
}

/// Loads all executors of installed games
///
/// # Arguments
/// * `base_path` - storage root
/// * `server_url` - server
/// * `user_id` - user
/// * `jwt` - JWT of the user
/// * `force_overwrite` - replace local changes
/// * `store` - config store of the app
///
/// # Returns
/// Map executor id to config
///
/// # Errors
/// Err when saving fails
#[tauri::command]
pub async fn sync_all_executors(
    base_path: String,
    server_url: String,
    user_id: String,
    jwt: String,
    force_overwrite: Option<bool>,
    store: tauri::State<'_, ConfigStore>,
) -> Result<BTreeMap<String, ExecutorConfig>, String> {
    let scope = Scope::new(&base_path, &server_url, &user_id);
    let overwrite = force_overwrite.unwrap_or(false);
    let url = format!("{}/api/gm/executors", server_url.trim_end_matches('/'));
    let clean_jwt = jwt.trim_matches('"');

    let res = reqwest::Client::new()
        .get(&url)
        .header("Authorization", format!("Bearer {}", clean_jwt))
        .send()
        .await
        .map_err(|e| format!("Network error: {}", e))?;

    if !res.status().is_success() {
        return Err(format!("Server returned status: {}", res.status()));
    }

    let remote_map = res
        .json::<HashMap<String, ExecutorConfig>>()
        .await
        .map_err(|e| format!("Failed to parse JSON: {}", e))?;

    store.mutate(&scope, |library| {
        for (k_id, mut exec) in remote_map {
            let id = if exec.id.trim().is_empty() {
                k_id
            } else {
                exec.id.clone()
            };
            exec.id = id.clone();

            let is_local = library
                .executors
                .get(&id)
                .map(|existing| existing.is_local_override)
                .unwrap_or(false);

            if overwrite || !is_local {
                exec.is_local_override = false;
                library.executors.insert(id, exec);
            }
        }
        library.executors.clone()
    })
}

/// Polls new messages in the background
///
/// # Arguments
/// * `app` - app handle
/// * `state` - credentials
pub fn start_sync_loop(app: AppHandle, state: Arc<RwLock<AuthCredentials>>) {
    tauri::async_runtime::spawn(async move {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap_or_default();

        loop {
            sleep(Duration::from_secs(1)).await;

            let (server_url, token) = {
                let creds = state.read().await;
                (creds.server_url.clone(), creds.jwt_token.clone())
            };

            if let (Some(url), Some(jwt)) = (server_url, token) {
                let pull_endpoint = format!("{}/api/messaging/pull", url);

                if let Ok(response) = client
                    .get(&pull_endpoint)
                    .header("Authorization", format!("Bearer {}", jwt))
                    .send()
                    .await
                {
                    if response.status().is_success() {
                        if let Ok(raw_text) = response.text().await {
                            if !raw_text.trim().is_empty() && raw_text != "[]" {
                                if let Ok(messages) = serde_json::from_str::<Vec<RawMessage>>(&raw_text) {
                                    for msg in messages {
                                        process_incoming_message(&app, msg);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    });
}

/// Helper Method: Shows a notification or handles a system message
///
/// # Arguments
/// * `app` - app handle
/// * `msg` - message
fn process_incoming_message(app: &AppHandle, msg: RawMessage) {
    let is_system_msg = msg.message.get("systemMessageType").is_some();

    if is_system_msg {
        if msg.chat_ids.as_ref().map_or(false, |ids| !ids.is_empty()) {
            let _ = app.emit("fream://chat-message", &msg);
        }
        let _ = app.emit("fream://system-event", &msg);
    } else {
        let _ = app.emit("fream://chat-message", &msg);
    }
}