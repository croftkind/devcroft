use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use devcroft_next_agent_runtime::{
    AntigravityAdapter, ClaudeAdapter, CodexAdapter, ProfileAccountConfig,
    ProviderAvailabilityReport, ProviderAvailabilityState, ProviderDriver,
    ProviderModelInfo as RuntimeModelInfo,
};
use devcroft_next_protocol::v1::{
    DeleteProfileRequest, DeleteProfileResponse, ListProviderModelsRequest,
    ListProviderModelsResponse, Profile, ProviderAvailability, ProviderEffortOption,
    ProviderInstance, ProviderInstanceInput, ProviderKind, ProviderModelInfo, UpsertProfileRequest,
    UsageSummaryResponse,
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::json;
use uuid::Uuid;

use crate::{
    db::{
        EventBus, HostDb, WorkspaceRegistry, append_stream_event,
        host_db::{query_committed_creation_workspace_ids, query_pending_workspace_deletion_ids},
        insert_receipt, lookup_receipt,
    },
    error::{HostError, hash_payload, now_ms, require_text},
};

const MODEL_CACHE_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ModelCacheKey {
    provider: i32,
    home_dir: String,
    app_data_dir: String,
    shared_default_account: bool,
    config_json: Option<String>,
}

#[derive(Default)]
struct ModelCacheState {
    next_gen: u64,
    latest_started_gen: HashMap<ModelCacheKey, u64>,
    entries: HashMap<ModelCacheKey, (Instant, ListProviderModelsResponse)>,
}

pub struct ProfileManager {
    host_db: Arc<HostDb>,
    workspaces: Arc<WorkspaceRegistry>,
    events: Arc<EventBus>,
    model_cache: Mutex<ModelCacheState>,
}

impl ProfileManager {
    pub fn new(
        host_db: Arc<HostDb>,
        workspaces: Arc<WorkspaceRegistry>,
        events: Arc<EventBus>,
    ) -> Self {
        Self {
            host_db,
            workspaces,
            events,
            model_cache: Mutex::new(ModelCacheState::default()),
        }
    }

    pub fn list(&self) -> Result<Vec<Profile>, HostError> {
        self.host_db.with_conn(load_all_profiles)
    }

    pub fn get(&self, profile_id: &str) -> Result<Profile, HostError> {
        let profile_id = require_text(profile_id, "profile_id is required")?;
        self.host_db.with_conn(|conn| {
            load_profile(conn, profile_id)?
                .ok_or_else(|| HostError::NotFound(format!("profile '{profile_id}' was not found")))
        })
    }

    pub fn exists(&self, profile_id: &str) -> Result<bool, HostError> {
        let profile_id = profile_id.trim();
        if profile_id.is_empty() {
            return Ok(false);
        }
        self.host_db.with_conn(|conn| {
            let found: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM profiles WHERE profile_id = ?1",
                    params![profile_id],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(found.is_some())
        })
    }

    pub fn upsert(&self, req: UpsertProfileRequest) -> Result<Profile, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let name = require_text(&req.name, "profile name is required")?;
        let validated_instances = validate_provider_instances(&req.provider_instances)?;

        let payload_hash = hash_payload(&json!({
            "profile_id": req.profile_id.trim(),
            "name": name,
            "gh_config_dir": req.gh_config_dir.trim(),
            "git_author_name": req.git_author_name.trim(),
            "git_author_email": req.git_author_email.trim(),
            "ssh_command": req.ssh_command.trim(),
            "instructions_md": req.instructions_md,
            "skills_dir": req.skills_dir.trim(),
            "provider_instances": validated_instances.iter().map(|inst| json!({
                "provider_instance_id": inst.provider_instance_id,
                "provider": inst.provider_db,
                "display_name": inst.display_name,
                "home_dir": inst.home_dir,
                "app_data_dir": inst.app_data_dir,
                "shared_default_account": inst.shared_default_account,
                "default_model": inst.default_model,
                "default_effort": inst.default_effort,
                "config_json": inst.config_json,
            })).collect::<Vec<_>>(),
        }));

        let (profile_id, _) = self.host_db.with_tx_post_commit(
            |tx| {
                if let Some(receipt_json) =
                    lookup_receipt(tx, command_id, "upsert_profile", &payload_hash)?
                {
                    let receipt: serde_json::Value = serde_json::from_str(&receipt_json)?;
                    if let Some(id) = receipt.get("profile_id").and_then(|v| v.as_str()) {
                        return Ok((id.to_owned(), None));
                    }
                }

                let now = now_ms();
                let requested_id = req.profile_id.trim();
                let profile_id = if requested_id.is_empty() {
                    format!("prof-{}", Uuid::new_v4())
                } else {
                    requested_id.to_owned()
                };

                let existing: Option<i64> = tx
                    .query_row(
                        "SELECT created_at_ms FROM profiles WHERE profile_id = ?1",
                        params![profile_id],
                        |row| row.get(0),
                    )
                    .optional()?;

                let duplicate_name: Option<String> = tx
                    .query_row(
                        "SELECT profile_id FROM profiles WHERE name = ?1 COLLATE NOCASE AND profile_id != ?2",
                        params![name, profile_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if duplicate_name.is_some() {
                    return Err(HostError::InvalidArgument(format!(
                        "a profile named '{name}' already exists"
                    )));
                }

                if existing.is_some() {
                    tx.execute(
                        "UPDATE profiles
                         SET name = ?1, gh_config_dir = ?2, git_author_name = ?3,
                             git_author_email = ?4, ssh_command = ?5, instructions_md = ?6,
                             skills_dir = ?7, updated_at_ms = ?8
                         WHERE profile_id = ?9",
                        params![
                            name,
                            req.gh_config_dir.trim(),
                            req.git_author_name.trim(),
                            req.git_author_email.trim(),
                            req.ssh_command.trim(),
                            req.instructions_md,
                            req.skills_dir.trim(),
                            now,
                            profile_id
                        ],
                    )?;
                } else {
                    if !requested_id.is_empty() {
                        return Err(HostError::NotFound(format!(
                            "profile '{requested_id}' was not found"
                        )));
                    }
                    tx.execute(
                        "INSERT INTO profiles (
                             profile_id, name, gh_config_dir, git_author_name, git_author_email,
                             ssh_command, instructions_md, skills_dir, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        params![
                            profile_id,
                            name,
                            req.gh_config_dir.trim(),
                            req.git_author_name.trim(),
                            req.git_author_email.trim(),
                            req.ssh_command.trim(),
                            req.instructions_md,
                            req.skills_dir.trim(),
                            now,
                            now
                        ],
                    )?;
                }

                let mut keep_ids = HashSet::new();
                for instance in &validated_instances {
                    let instance_id = if instance.provider_instance_id.is_empty() {
                        format!("pi-{}", Uuid::new_v4())
                    } else {
                        instance.provider_instance_id.clone()
                    };
                    keep_ids.insert(instance_id.clone());

                    let owner: Option<String> = tx
                        .query_row(
                            "SELECT profile_id FROM provider_instances WHERE provider_instance_id = ?1",
                            params![instance_id],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if let Some(owner_profile_id) = owner {
                        if owner_profile_id != profile_id {
                            return Err(HostError::InvalidArgument(format!(
                                "provider_instance_id '{instance_id}' belongs to another profile"
                            )));
                        }
                        tx.execute(
                            "UPDATE provider_instances
                             SET provider = ?1, display_name = ?2, home_dir = ?3, app_data_dir = ?4,
                                 shared_default_account = ?5, default_model = ?6, default_effort = ?7,
                                 config_json = ?8, updated_at_ms = ?9
                             WHERE provider_instance_id = ?10",
                            params![
                                instance.provider_db,
                                instance.display_name,
                                instance.home_dir,
                                instance.app_data_dir,
                                i64::from(instance.shared_default_account),
                                instance.default_model,
                                instance.default_effort,
                                instance.config_json,
                                now,
                                instance_id
                            ],
                        )?;
                    } else {
                        tx.execute(
                            "INSERT INTO provider_instances (
                                 provider_instance_id, profile_id, provider, display_name, home_dir,
                                 app_data_dir, shared_default_account, default_model, default_effort,
                                 config_json, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                            params![
                                instance_id,
                                profile_id,
                                instance.provider_db,
                                instance.display_name,
                                instance.home_dir,
                                instance.app_data_dir,
                                i64::from(instance.shared_default_account),
                                instance.default_model,
                                instance.default_effort,
                                instance.config_json,
                                now,
                                now
                            ],
                        )?;
                    }
                }

                let mut existing_ids_stmt = tx.prepare(
                    "SELECT provider_instance_id FROM provider_instances WHERE profile_id = ?1",
                )?;
                let existing_ids: Vec<String> = existing_ids_stmt
                    .query_map(params![profile_id], |row| row.get(0))?
                    .collect::<Result<Vec<_>, _>>()?;
                drop(existing_ids_stmt);
                for old_id in existing_ids {
                    if !keep_ids.contains(&old_id) {
                        tx.execute(
                            "DELETE FROM provider_instances WHERE provider_instance_id = ?1",
                            params![old_id],
                        )?;
                    }
                }

                let evt = append_stream_event(
                    tx,
                    "host:profiles",
                    "profile_upserted",
                    &json!({ "profile_id": profile_id, "name": name }),
                )?;
                insert_receipt(
                    tx,
                    command_id,
                    "upsert_profile",
                    &payload_hash,
                    &json!({ "profile_id": profile_id }).to_string(),
                )?;

                Ok((profile_id, Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    self.model_cache
                        .lock()
                        .expect("model cache lock")
                        .entries
                        .clear();
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        self.get(&profile_id)
    }

    pub fn delete(&self, req: DeleteProfileRequest) -> Result<DeleteProfileResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let profile_id = require_text(&req.profile_id, "profile_id is required")?;
        let payload_hash = hash_payload(&json!({ "profile_id": profile_id }));

        // Coordinate with `CreateWorkspace` publication inside the `host.db` transaction lock
        // (lock order: host.db -> WorkspaceRegistry -> workspace.db).
        let (response, _) = self.host_db.with_tx_post_commit(
            |tx| {
                if let Some(receipt_json) =
                    lookup_receipt(tx, command_id, "delete_profile", &payload_hash)?
                {
                    let receipt: serde_json::Value = serde_json::from_str(&receipt_json)?;
                    return Ok((
                        DeleteProfileResponse {
                            deleted: receipt
                                .get("deleted")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(true),
                        },
                        None,
                    ));
                }

                // Strict cross-workspace scan: refuse deletion if any workspace (including any
                // committed receipt-backed workspace whose crash-left creation marker remains)
                // references this profile OR if any existing workspace DB cannot be inspected.
                let deleting_ids = query_pending_workspace_deletion_ids(tx)?;
                let committed_creation_ids = query_committed_creation_workspace_ids(tx)?;
                for ws_db in self
                    .workspaces
                    .open_all_strict_with_state(&deleting_ids, &committed_creation_ids)?
                {
                    if ws_db.profile_id()?.as_deref() == Some(profile_id) {
                        return Err(HostError::FailedPrecondition(format!(
                            "cannot delete profile '{profile_id}': workspace '{}' still references it",
                            ws_db.workspace_id()
                        )));
                    }
                }

                let exists: Option<i64> = tx
                    .query_row(
                        "SELECT 1 FROM profiles WHERE profile_id = ?1",
                        params![profile_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if exists.is_none() {
                    return Err(HostError::NotFound(format!(
                        "profile '{profile_id}' was not found"
                    )));
                }

                let has_general_chat: Option<String> = tx
                    .query_row(
                        "SELECT conversation_id FROM general_conversations WHERE profile_id = ?1 LIMIT 1",
                        params![profile_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                if let Some(conv_id) = has_general_chat {
                    return Err(HostError::FailedPrecondition(format!(
                        "cannot delete profile '{profile_id}': general conversation '{conv_id}' still references it"
                    )));
                }

                tx.execute(
                    "DELETE FROM profiles WHERE profile_id = ?1",
                    params![profile_id],
                )?;
                let evt = append_stream_event(
                    tx,
                    "host:profiles",
                    "profile_deleted",
                    &json!({ "profile_id": profile_id }),
                )?;
                insert_receipt(
                    tx,
                    command_id,
                    "delete_profile",
                    &payload_hash,
                    &json!({ "deleted": true }).to_string(),
                )?;

                Ok((DeleteProfileResponse { deleted: true }, Some(evt)))
            },
            |(_, evt)| {
                if let Some(evt) = evt {
                    self.model_cache
                        .lock()
                        .expect("model cache lock")
                        .entries
                        .clear();
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        Ok(response)
    }

    pub fn usage_summary(&self, profile_id: &str) -> Result<UsageSummaryResponse, HostError> {
        let profile = self.get(profile_id)?;
        Ok(UsageSummaryResponse {
            profile_id: profile.profile_id,
            entries: Vec::new(),
        })
    }

    pub async fn list_provider_models(
        &self,
        req: ListProviderModelsRequest,
    ) -> Result<ListProviderModelsResponse, HostError> {
        let (provider_kind, home_dir, app_data_dir, shared_default_account, config_json) =
            if !req.provider_instance_id.trim().is_empty() {
                let pi_id = req.provider_instance_id.trim().to_owned();
                let found = self.host_db.with_conn(|conn| {
                    conn.query_row(
                    "SELECT provider, home_dir, app_data_dir, shared_default_account, config_json
                         FROM provider_instances
                         WHERE provider_instance_id = ?1",
                    params![pi_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, i64>(3)? != 0,
                            row.get::<_, String>(4)?,
                        ))
                    },
                )
                .optional()
                .map_err(HostError::from)
                })?;
                let Some((provider_str, home_dir, app_data_dir, shared, config_json)) = found
                else {
                    return Err(HostError::NotFound(format!(
                        "provider_instance '{}' was not found",
                        req.provider_instance_id.trim()
                    )));
                };
                let kind = match provider_str.as_str() {
                    "codex" => ProviderKind::Codex,
                    "claude" => ProviderKind::Claude,
                    "antigravity" => ProviderKind::Antigravity,
                    "scripted" => ProviderKind::Scripted,
                    _ => ProviderKind::Unspecified,
                };
                (kind, home_dir, app_data_dir, shared, Some(config_json))
            } else {
                let kind =
                    ProviderKind::try_from(req.provider).unwrap_or(ProviderKind::Unspecified);
                if kind == ProviderKind::Unspecified {
                    return Err(HostError::InvalidArgument(
                        "provider or provider_instance_id is required".to_owned(),
                    ));
                }
                (
                    kind,
                    req.home_dir.trim().to_owned(),
                    req.app_data_dir.trim().to_owned(),
                    req.shared_default_account,
                    None,
                )
            };

        match provider_kind {
            ProviderKind::Codex | ProviderKind::Claude | ProviderKind::Antigravity => {
                let driver = match provider_kind {
                    ProviderKind::Antigravity => ProviderDriver::Antigravity,
                    ProviderKind::Claude => ProviderDriver::Claude,
                    _ => ProviderDriver::Codex,
                };
                let mut account = ProfileAccountConfig::for_driver(driver);
                account.home_dir = (!home_dir.is_empty()).then(|| PathBuf::from(&home_dir));
                account.app_data_dir = (!app_data_dir.is_empty()).then(|| app_data_dir.clone());
                account.shared_default_account = shared_default_account;
                account.config_json = config_json.clone();
                let cache_key = ModelCacheKey {
                    provider: provider_kind as i32,
                    home_dir,
                    app_data_dir,
                    shared_default_account,
                    config_json,
                };
                let request_gen = {
                    let mut guard = self.model_cache.lock().expect("model cache lock");
                    if !req.force_refresh
                        && let Some((fetched_at, cached)) = guard.entries.get(&cache_key)
                        && fetched_at.elapsed() < MODEL_CACHE_TTL
                    {
                        return Ok(cached.clone());
                    }
                    guard.next_gen = guard.next_gen.wrapping_add(1);
                    let request_gen = guard.next_gen;
                    guard
                        .latest_started_gen
                        .insert(cache_key.clone(), request_gen);
                    request_gen
                };

                let response = match driver {
                    ProviderDriver::Antigravity => {
                        let adapter =
                            AntigravityAdapter::new(self.workspaces.data_root().to_path_buf());
                        if let Some(precheck) = adapter.precheck_availability(&account) {
                            ListProviderModelsResponse {
                                provider: provider_kind as i32,
                                models: Vec::new(),
                                live: false,
                                note: precheck.detail.clone(),
                                availability: availability_to_proto(precheck.state) as i32,
                                availability_detail: precheck.detail,
                            }
                        } else {
                            match adapter.list_models(&account).await {
                                Ok(models) => ListProviderModelsResponse {
                                    provider: provider_kind as i32,
                                    models: models
                                        .into_iter()
                                        .map(runtime_model_to_proto)
                                        .collect(),
                                    live: true,
                                    note: String::new(),
                                    availability: ProviderAvailability::Authenticated as i32,
                                    availability_detail: String::new(),
                                },
                                Err(err) => {
                                    let msg = format!("{err:#}");
                                    let is_signed_out =
                                        msg.to_lowercase().contains("authentication")
                                            || msg.contains("-32000")
                                            || msg.to_lowercase().contains("sign in");
                                    ListProviderModelsResponse {
                                        provider: provider_kind as i32,
                                        models: Vec::new(),
                                        live: false,
                                        note: msg.clone(),
                                        availability: if is_signed_out {
                                            ProviderAvailability::SignedOut as i32
                                        } else {
                                            ProviderAvailability::Unavailable as i32
                                        },
                                        availability_detail: if is_signed_out {
                                            "Antigravity account is signed out for this profile."
                                                .to_owned()
                                        } else {
                                            msg
                                        },
                                    }
                                }
                            }
                        }
                    }
                    ProviderDriver::Claude => {
                        let adapter = ClaudeAdapter::new();
                        let avail = adapter.probe_availability(&account).await;
                        if matches!(
                            avail.state,
                            ProviderAvailabilityState::MissingBinary
                                | ProviderAvailabilityState::UnsupportedMode
                        ) {
                            ListProviderModelsResponse {
                                provider: provider_kind as i32,
                                models: Vec::new(),
                                live: false,
                                note: avail.detail.clone(),
                                availability: availability_to_proto(avail.state) as i32,
                                availability_detail: avail.detail,
                            }
                        } else {
                            build_probe_response(
                                provider_kind,
                                avail,
                                adapter.list_models(&account).await,
                            )
                        }
                    }
                    _ => {
                        let adapter = CodexAdapter::new();
                        let avail = adapter.probe_availability(&account).await;
                        if matches!(
                            avail.state,
                            ProviderAvailabilityState::MissingBinary
                                | ProviderAvailabilityState::UnsupportedMode
                        ) {
                            ListProviderModelsResponse {
                                provider: provider_kind as i32,
                                models: Vec::new(),
                                live: false,
                                note: avail.detail.clone(),
                                availability: availability_to_proto(avail.state) as i32,
                                availability_detail: avail.detail,
                            }
                        } else {
                            build_probe_response(
                                provider_kind,
                                avail,
                                adapter.list_models(&account).await,
                            )
                        }
                    }
                };

                {
                    let mut guard = self.model_cache.lock().expect("model cache lock");
                    if guard.latest_started_gen.get(&cache_key).copied() == Some(request_gen) {
                        guard
                            .entries
                            .insert(cache_key, (Instant::now(), response.clone()));
                    }
                }
                Ok(response)
            }
            ProviderKind::Scripted => Ok(ListProviderModelsResponse {
                provider: provider_kind as i32,
                models: vec![ProviderModelInfo {
                    slug: "scripted-v1".to_owned(),
                    display_name: "Scripted v1".to_owned(),
                    description: "Deterministic local test provider".to_owned(),
                    is_default: true,
                    default_effort: String::new(),
                    supported_efforts: Vec::new(),
                }],
                live: true,
                note: String::new(),
                availability: ProviderAvailability::Authenticated as i32,
                availability_detail: String::new(),
            }),
            ProviderKind::Unspecified => Err(HostError::InvalidArgument(
                "provider is required".to_owned(),
            )),
        }
    }

    /// Validates explicit model/effort overrides against the cached capability catalog when known.
    /// When no capability catalog is cached for this instance, overrides pass through to the provider.
    pub fn validate_model_override(
        &self,
        instance: &ProviderInstance,
        requested_model: &str,
        resolved_model: &str,
        requested_effort: &str,
    ) -> Result<(), HostError> {
        if requested_model.is_empty() && requested_effort.is_empty() {
            return Ok(());
        }
        let key = ModelCacheKey {
            provider: instance.provider,
            home_dir: instance.home_dir.clone(),
            app_data_dir: instance.app_data_dir.clone(),
            shared_default_account: instance.shared_default_account,
            config_json: Some(instance.config_json.clone()),
        };
        let cached = {
            let guard = self.model_cache.lock().expect("model cache lock");
            guard
                .entries
                .get(&key)
                .filter(|(fetched_at, _)| fetched_at.elapsed() < MODEL_CACHE_TTL)
                .map(|(_, resp)| resp.clone())
        };
        let Some(resp) = cached.filter(|r| r.live && !r.models.is_empty()) else {
            return Ok(());
        };

        if !requested_model.is_empty() && !resp.models.iter().any(|m| m.slug == requested_model) {
            return Err(HostError::InvalidArgument(format!(
                "model '{requested_model}' is not supported by provider instance '{}'",
                instance.provider_instance_id
            )));
        }
        if !requested_effort.is_empty() {
            let target = if !resolved_model.is_empty() {
                resp.models.iter().find(|m| m.slug == resolved_model)
            } else {
                resp.models
                    .iter()
                    .find(|m| m.is_default)
                    .or_else(|| resp.models.first())
            };
            if let Some(model_info) = target {
                if model_info.supported_efforts.is_empty() {
                    return Err(HostError::InvalidArgument(format!(
                        "model '{}' does not support effort overrides",
                        model_info.slug
                    )));
                }
                if !model_info
                    .supported_efforts
                    .iter()
                    .any(|opt| opt.value.eq_ignore_ascii_case(requested_effort))
                {
                    return Err(HostError::InvalidArgument(format!(
                        "effort '{requested_effort}' is not supported for model '{}'",
                        model_info.slug
                    )));
                }
            }
        }
        Ok(())
    }
}

fn availability_to_proto(state: ProviderAvailabilityState) -> ProviderAvailability {
    match state {
        ProviderAvailabilityState::Authenticated => ProviderAvailability::Authenticated,
        ProviderAvailabilityState::SignedOut => ProviderAvailability::SignedOut,
        ProviderAvailabilityState::MissingBinary => ProviderAvailability::MissingBinary,
        ProviderAvailabilityState::UnsupportedMode => ProviderAvailability::UnsupportedMode,
        ProviderAvailabilityState::Unavailable => ProviderAvailability::Unavailable,
    }
}

fn build_probe_response(
    provider_kind: ProviderKind,
    avail: ProviderAvailabilityReport,
    models: anyhow::Result<Vec<RuntimeModelInfo>>,
) -> ListProviderModelsResponse {
    match models {
        Ok(models) => ListProviderModelsResponse {
            provider: provider_kind as i32,
            models: models.into_iter().map(runtime_model_to_proto).collect(),
            live: true,
            note: String::new(),
            availability: availability_to_proto(avail.state) as i32,
            availability_detail: avail.detail,
        },
        Err(err) => ListProviderModelsResponse {
            provider: provider_kind as i32,
            models: Vec::new(),
            live: false,
            note: format!("{err:#}"),
            availability: availability_to_proto(avail.state) as i32,
            availability_detail: avail.detail,
        },
    }
}

fn runtime_model_to_proto(model: RuntimeModelInfo) -> ProviderModelInfo {
    ProviderModelInfo {
        slug: model.slug,
        display_name: model.display_name,
        description: model.description,
        is_default: model.is_default,
        default_effort: model.default_effort,
        supported_efforts: model
            .supported_efforts
            .into_iter()
            .map(|e| ProviderEffortOption {
                value: e.value,
                description: e.description,
            })
            .collect(),
    }
}

struct ValidatedInstance {
    provider_instance_id: String,
    provider_db: &'static str,
    display_name: String,
    home_dir: String,
    app_data_dir: String,
    shared_default_account: bool,
    default_model: String,
    default_effort: String,
    config_json: String,
}

fn validate_provider_instances(
    inputs: &[ProviderInstanceInput],
) -> Result<Vec<ValidatedInstance>, HostError> {
    let mut seen_ids = HashSet::new();
    let mut out = Vec::with_capacity(inputs.len());
    for input in inputs {
        let provider_kind =
            ProviderKind::try_from(input.provider).unwrap_or(ProviderKind::Unspecified);
        let provider_db = match provider_kind {
            ProviderKind::Codex => "codex",
            ProviderKind::Claude => "claude",
            ProviderKind::Antigravity => "antigravity",
            ProviderKind::Scripted => "scripted",
            ProviderKind::Unspecified => {
                return Err(HostError::InvalidArgument(
                    "provider_instance requires a valid provider kind".to_owned(),
                ));
            }
        };
        let display_name = require_text(
            &input.display_name,
            "provider_instance display_name is required",
        )?
        .to_owned();
        let instance_id = input.provider_instance_id.trim().to_owned();
        if !instance_id.is_empty() && !seen_ids.insert(instance_id.clone()) {
            return Err(HostError::InvalidArgument(format!(
                "duplicate provider_instance_id '{instance_id}'"
            )));
        }
        let app_data_dir = input.app_data_dir.trim().to_owned();
        if provider_kind == ProviderKind::Antigravity && !app_data_dir.is_empty() {
            AntigravityAdapter::validate_app_data_dir(&app_data_dir)
                .map_err(|err| HostError::InvalidArgument(err.to_string()))?;
        }
        let config_json = if input.config_json.trim().is_empty() {
            "{}".to_owned()
        } else {
            let parsed: serde_json::Value =
                serde_json::from_str(&input.config_json).map_err(|e| {
                    HostError::InvalidArgument(format!("invalid provider config_json: {e}"))
                })?;
            if !parsed.is_object() {
                return Err(HostError::InvalidArgument(
                    "provider config_json must be a JSON object".to_owned(),
                ));
            }
            parsed.to_string()
        };
        let home_dir = input.home_dir.trim().to_owned();
        let shared_default_account = input.shared_default_account
            && (provider_kind != ProviderKind::Antigravity || home_dir.is_empty());
        out.push(ValidatedInstance {
            provider_instance_id: instance_id,
            provider_db,
            display_name,
            home_dir,
            app_data_dir,
            shared_default_account,
            default_model: input.default_model.trim().to_owned(),
            default_effort: input.default_effort.trim().to_owned(),
            config_json,
        });
    }
    Ok(out)
}

fn load_all_profiles(conn: &Connection) -> Result<Vec<Profile>, HostError> {
    let mut stmt =
        conn.prepare("SELECT profile_id FROM profiles ORDER BY created_at_ms ASC, name ASC")?;
    let ids: Vec<String> = stmt
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<_>, _>>()?;
    drop(stmt);
    let mut profiles = Vec::with_capacity(ids.len());
    for id in ids {
        if let Some(profile) = load_profile(conn, &id)? {
            profiles.push(profile);
        }
    }
    Ok(profiles)
}

fn load_profile(conn: &Connection, profile_id: &str) -> Result<Option<Profile>, HostError> {
    let profile = conn
        .query_row(
            "SELECT profile_id, name, gh_config_dir, git_author_name, git_author_email,
                    ssh_command, instructions_md, skills_dir, created_at_ms, updated_at_ms
             FROM profiles
             WHERE profile_id = ?1",
            params![profile_id],
            |row| {
                Ok(Profile {
                    profile_id: row.get(0)?,
                    name: row.get(1)?,
                    gh_config_dir: row.get(2)?,
                    git_author_name: row.get(3)?,
                    git_author_email: row.get(4)?,
                    ssh_command: row.get(5)?,
                    instructions_md: row.get(6)?,
                    skills_dir: row.get(7)?,
                    provider_instances: Vec::new(),
                    created_at_ms: row.get(8)?,
                    updated_at_ms: row.get(9)?,
                })
            },
        )
        .optional()?;
    let Some(mut profile) = profile else {
        return Ok(None);
    };

    let mut stmt = conn.prepare(
        "SELECT provider_instance_id, profile_id, provider, display_name, home_dir,
                app_data_dir, shared_default_account, default_model, default_effort,
                config_json, created_at_ms, updated_at_ms
         FROM provider_instances
         WHERE profile_id = ?1
         ORDER BY created_at_ms ASC, display_name ASC",
    )?;
    let mut rows = stmt.query(params![profile_id])?;
    while let Some(row) = rows.next()? {
        let provider_str: String = row.get(2)?;
        let provider = match provider_str.as_str() {
            "codex" => ProviderKind::Codex,
            "claude" => ProviderKind::Claude,
            "antigravity" => ProviderKind::Antigravity,
            "scripted" => ProviderKind::Scripted,
            _ => ProviderKind::Unspecified,
        };
        profile.provider_instances.push(ProviderInstance {
            provider_instance_id: row.get(0)?,
            profile_id: row.get(1)?,
            provider: provider as i32,
            display_name: row.get(3)?,
            home_dir: row.get(4)?,
            app_data_dir: row.get(5)?,
            shared_default_account: row.get::<_, i64>(6)? != 0,
            default_model: row.get(7)?,
            default_effort: row.get(8)?,
            config_json: row.get(9)?,
            created_at_ms: row.get(10)?,
            updated_at_ms: row.get(11)?,
        });
    }
    Ok(Some(profile))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_model_override_enforces_cached_catalog_and_allows_uncached() {
        let dir = tempfile::tempdir().expect("tempdir");
        let host_db = Arc::new(HostDb::open(dir.path()).expect("open host db"));
        let workspaces = Arc::new(WorkspaceRegistry::new(
            dir.path().to_path_buf(),
            host_db.clone(),
        ));
        let events = EventBus::new();
        let manager = ProfileManager::new(host_db, workspaces, events);

        let instance = ProviderInstance {
            provider_instance_id: "pi-agy-1".to_owned(),
            profile_id: "prof-1".to_owned(),
            provider: ProviderKind::Antigravity as i32,
            display_name: "Antigravity".to_owned(),
            home_dir: "/tmp/agy-home".to_owned(),
            app_data_dir: String::new(),
            shared_default_account: false,
            default_model: "gemini-4-neon".to_owned(),
            default_effort: "high".to_owned(),
            config_json: "{}".to_owned(),
            created_at_ms: 0,
            updated_at_ms: 0,
        };

        // Without a cached catalog, explicit overrides pass through.
        assert!(
            manager
                .validate_model_override(&instance, "unknown-model", "unknown-model", "ultra")
                .is_ok()
        );

        // Populate cached catalog with one configurable model and one fixed-effort model.
        let key = ModelCacheKey {
            provider: instance.provider,
            home_dir: instance.home_dir.clone(),
            app_data_dir: instance.app_data_dir.clone(),
            shared_default_account: instance.shared_default_account,
            config_json: Some(instance.config_json.clone()),
        };
        manager.model_cache.lock().unwrap().entries.insert(
            key,
            (
                Instant::now(),
                ListProviderModelsResponse {
                    provider: instance.provider,
                    models: vec![
                        ProviderModelInfo {
                            slug: "gemini-4-neon".to_owned(),
                            display_name: "Gemini 4 Neon".to_owned(),
                            description: String::new(),
                            is_default: true,
                            default_effort: "high".to_owned(),
                            supported_efforts: vec![
                                ProviderEffortOption {
                                    value: "low".to_owned(),
                                    description: String::new(),
                                },
                                ProviderEffortOption {
                                    value: "high".to_owned(),
                                    description: String::new(),
                                },
                            ],
                        },
                        ProviderModelInfo {
                            slug: "orchestrator-fixed".to_owned(),
                            display_name: "Orchestrator".to_owned(),
                            description: String::new(),
                            is_default: false,
                            default_effort: String::new(),
                            supported_efforts: Vec::new(),
                        },
                    ],
                    live: true,
                    note: String::new(),
                    availability: ProviderAvailability::Authenticated as i32,
                    availability_detail: String::new(),
                },
            ),
        );

        // Supported model and effort succeed.
        assert!(
            manager
                .validate_model_override(&instance, "gemini-4-neon", "gemini-4-neon", "low")
                .is_ok()
        );
        // Unknown model is rejected.
        assert!(
            manager
                .validate_model_override(&instance, "nonexistent", "nonexistent", "")
                .is_err()
        );
        // Unsupported effort on configurable model is rejected.
        assert!(
            manager
                .validate_model_override(&instance, "gemini-4-neon", "gemini-4-neon", "ultra")
                .is_err()
        );
        // Effort override on fixed-effort model is rejected, while empty effort succeeds.
        assert!(
            manager
                .validate_model_override(
                    &instance,
                    "orchestrator-fixed",
                    "orchestrator-fixed",
                    "high"
                )
                .is_err()
        );
        assert!(
            manager
                .validate_model_override(&instance, "orchestrator-fixed", "orchestrator-fixed", "")
                .is_ok()
        );
    }
}
