use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use devcroft_next_agent_runtime::{
    AntigravityAdapter, ClaudeAdapter, CodexAdapter, McpServerSpec, ProviderAvailabilityReport,
    ProviderAvailabilityState, ProviderDriver, ProviderModelInfo as RuntimeModelInfo, ScrubbedEnv,
    usage::{ProviderUsage, RateLimitWindow},
};
use devcroft_next_protocol::v1::{
    AgentRole, AgentRoleBinding, DeleteProfileRequest, DeleteProfileResponse, EventEnvelope,
    ListProviderModelsRequest, ListProviderModelsResponse, Profile, ProviderAvailability,
    ProviderEffortOption, ProviderInstance, ProviderInstanceInput, ProviderKind, ProviderModelInfo,
    ProviderUsageEntry, UpsertProfileRequest, UsageSummaryResponse,
};

mod managed_account;
#[cfg(target_os = "macos")]
pub(crate) use managed_account::configure_agent_gh;
pub(crate) use managed_account::{
    ProfileGitIdentity, inherit_git_defaults, lock_account_for_turn, managed_account,
    managed_github_dir, migrate_profile_directories, profile_terminal_env,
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
    github::GitHubCli,
};

const MODEL_CACHE_TTL: Duration = Duration::from_secs(300);

type CatalogResult = Result<ListProviderModelsResponse, String>;
struct ModelFlight {
    config: String,
    provider: i32,
    forced: bool,
    sender: tokio::sync::watch::Sender<Option<CatalogResult>>,
}

fn read_catalog(
    conn: &Connection,
    id: &str,
) -> Result<Option<(i64, ListProviderModelsResponse)>, HostError> {
    let row = conn.query_row(
        "SELECT fetched_at_ms, models_json, provider, availability, availability_detail, note, live
         FROM provider_model_catalogs WHERE provider_instance_id = ?1",
        [id],
        |r| Ok((r.get(0)?, r.get::<_,String>(1)?, ListProviderModelsResponse {
            provider: r.get(2)?,
            availability: r.get(3)?,
            availability_detail: r.get(4)?,
            note: r.get(5)?,
            live: r.get(6)?,
            models: vec![],
        })),
    ).optional()?;
    row.map(|(at, json, mut response)| {
        response.models = serde_json::from_str(&json)?;
        Ok((at, response))
    })
    .transpose()
}

fn write_catalog(
    conn: &Connection,
    id: &str,
    r: &ListProviderModelsResponse,
) -> Result<(), HostError> {
    conn.execute(
        "INSERT OR REPLACE INTO provider_model_catalogs
        (provider_instance_id, provider, models_json, availability, availability_detail, note, live, fetched_at_ms)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        params![id, r.provider, serde_json::to_string(&r.models)?, r.availability,
            r.availability_detail, r.note, r.live, now_ms()],
    )?;
    Ok(())
}

struct QuotaReading {
    login_generation: Option<String>,
    fetched: Instant,
    observed_ms: i64,
    windows: Vec<RateLimitWindow>,
}

type QuotaSlot = Arc<tokio::sync::Mutex<Option<QuotaReading>>>;

pub struct ProfileManager {
    quota_cache: Mutex<HashMap<String, QuotaSlot>>,
    host_db: Arc<HostDb>,
    workspaces: Arc<WorkspaceRegistry>,
    events: Arc<EventBus>,
    model_flights: Mutex<HashMap<String, ModelFlight>>,
    pending_git_config_sync: Mutex<HashSet<String>>,
}

impl ProfileManager {
    pub(crate) async fn github_account(&self, profile_id: &str) -> Result<String, HostError> {
        let root = self.workspaces.data_root();
        GitHubCli::for_profile(root, &self.get(profile_id)?)?
            .account(root)
            .await
    }

    pub(crate) fn github_login(
        &self,
        profile_id: &str,
    ) -> Result<(PathBuf, Vec<String>, ScrubbedEnv), HostError> {
        let gh = GitHubCli::for_profile(self.workspaces.data_root(), &self.get(profile_id)?)?;
        let (command, env) = gh.login_command()?;
        Ok((gh.config_dir, command, env))
    }

    pub fn new(
        host_db: Arc<HostDb>,
        workspaces: Arc<WorkspaceRegistry>,
        events: Arc<EventBus>,
    ) -> Self {
        Self {
            host_db,
            workspaces,
            events,
            model_flights: Mutex::default(),
            quota_cache: Mutex::default(),
            pending_git_config_sync: Mutex::new(HashSet::new()),
        }
    }

    pub fn list(&self) -> Result<Vec<Profile>, HostError> {
        self.host_db.with_conn(load_all_profiles)
    }

    pub fn get(&self, profile_id: &str) -> Result<Profile, HostError> {
        let profile_id = require_text(profile_id, "profile_id is required")?;
        let profile = self.host_db.with_conn(|conn| {
            load_profile(conn, profile_id)?
                .ok_or_else(|| HostError::NotFound(format!("profile '{profile_id}' was not found")))
        })?;
        self.retry_pending_git_config_sync(&profile);
        Ok(profile)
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

    pub(crate) fn provider_login(
        &self,
        profile_id: &str,
        provider_instance_id: &str,
    ) -> Result<(PathBuf, Vec<String>, ScrubbedEnv, File), HostError> {
        let (profile, instance) = self
            .host_db
            .with_conn(|conn| find_provider(conn, provider_instance_id))?;
        if profile.profile_id != profile_id {
            return Err(HostError::NotFound(
                "Provider instance not found in this profile.".into(),
            ));
        }
        let data_root = self.workspaces.data_root();
        let (driver, binary, args) = match ProviderKind::try_from(instance.provider).ok() {
            Some(ProviderKind::Codex) => (
                ProviderDriver::Codex,
                CodexAdapter::new().binary().to_path_buf(),
                &["-c", "cli_auth_credentials_store=\"file\"", "login"][..],
            ),
            Some(ProviderKind::Claude) => (
                ProviderDriver::Claude,
                ClaudeAdapter::new()
                    .resolve_binary()
                    .map_err(|err| HostError::FailedPrecondition(format!("{err:#}")))?,
                &["auth", "login"][..],
            ),
            Some(ProviderKind::Antigravity) => (
                ProviderDriver::Antigravity,
                AntigravityAdapter::new(data_root.to_path_buf())
                    .sign_in_binary()
                    .map_err(|err| HostError::FailedPrecondition(format!("{err:#}")))?,
                &[
                    "acp",
                    "--login",
                    "--disable-telemetry",
                    "--include-default-customizations=false",
                ][..],
            ),
            _ => {
                return Err(HostError::InvalidArgument(
                    "This provider does not require sign-in.".into(),
                ));
            }
        };
        let mut account = managed_account(data_root, &profile, &instance, driver)?;
        // Authentication uses provider credentials only. Git identity and hooks are for agent runs.
        account.gh_config_dir = None;
        account.github_host = None;
        account.git_author_name = None;
        account.git_author_email = None;
        account.ssh_command = None;
        let home = account
            .managed_home
            .clone()
            .expect("sign-in provider must have a managed home");
        let env = ScrubbedEnv::build(&account, &BTreeMap::new());
        let command = std::iter::once(binary.to_string_lossy().into_owned())
            .chain(args.iter().map(|arg| (*arg).to_owned()))
            .collect();
        let login_lock = managed_account::begin_login(&home, || {
            let (deleting, committed_creations, blocking_general) =
                self.host_db.with_conn(|conn| {
                    let blocking_general = conn
                        .query_row(
                            "SELECT a.attempt_id
                         FROM general_attempts a JOIN general_work_requests wr USING (request_id)
                         WHERE wr.provider_instance_id = ?1
                           AND (a.status = 'uncertain'
                                OR (a.launch_started_at_ms IS NOT NULL AND a.status IN (
                                    'dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling'
                                )))
                         LIMIT 1",
                            [provider_instance_id],
                            |row| row.get::<_, String>(0),
                        )
                        .optional()?;
                    Ok((
                        query_pending_workspace_deletion_ids(conn)?,
                        query_committed_creation_workspace_ids(conn)?,
                        blocking_general,
                    ))
                })?;
            if let Some(attempt_id) = blocking_general {
                return Err(HostError::FailedPrecondition(format!(
                    "Wait for attempt '{attempt_id}' to finish or resolve it before signing in to this provider."
                )));
            }
            for workspace in self
                .workspaces
                .open_session_workspaces(&deleting, &committed_creations)?
            {
                let blocking_attempt = workspace.with_conn(|conn| {
                    conn.query_row(
                        "SELECT a.attempt_id
                         FROM attempts a JOIN work_requests wr USING (request_id)
                         WHERE wr.provider_instance_id = ?1
                           AND (a.status = 'uncertain'
                                OR (a.launch_started_at_ms IS NOT NULL AND a.status IN (
                                    'dispatching', 'running', 'background_running', 'waiting_for_input', 'cancelling'
                                )))
                         LIMIT 1",
                        [provider_instance_id],
                        |row| row.get::<_, String>(0),
                    )
                    .optional()
                    .map_err(Into::into)
                })?;
                if let Some(attempt_id) = blocking_attempt {
                    return Err(HostError::FailedPrecondition(format!(
                        "Wait for attempt '{attempt_id}' to finish or resolve it before signing in to this provider."
                    )));
                }
            }
            Ok(())
        })?;
        self.host_db.with_conn(|conn| {
            conn.execute(
                "DELETE FROM provider_usage_snapshots WHERE provider_instance_id = ?1",
                [provider_instance_id],
            )?;
            Ok(())
        })?;
        Ok((home, command, env, login_lock))
    }

    pub fn upsert(&self, req: UpsertProfileRequest) -> Result<Profile, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let name = require_text(&req.name, "profile name is required")?;
        let gh_config_dir = req.gh_config_dir.trim();
        if !gh_config_dir.is_empty()
            && (req.use_managed_github_config || !Path::new(gh_config_dir).is_absolute())
        {
            return Err(HostError::InvalidArgument(
                "Set an absolute directory for a custom GitHub CLI sign-in.".into(),
            ));
        }
        let github_host = validate_github_host(&req.github_host)?;
        let git_signing_format = validate_git_signing_format(&req.git_signing_format)?;
        let git_signing_key = validate_git_signing_key(&req.git_signing_key)?;
        let mcp_servers_json = validate_mcp_servers_json(&req.mcp_servers_json)?;
        let validated_instances = validate_provider_instances(&req.provider_instances)?;
        let validated_roles = validate_agent_roles(&req.agent_roles)?;

        let payload_hash = hash_payload(&json!({
            "profile_id": req.profile_id.trim(),
            "name": name,
            "gh_config_dir": gh_config_dir,
            "use_managed_github_config": req.use_managed_github_config,
            "github_host": github_host,
            "git_author_name": req.git_author_name.trim(),
            "git_author_email": req.git_author_email.trim(),
            "ssh_command": req.ssh_command.trim(),
            "git_signing_format": git_signing_format,
            "git_signing_key": git_signing_key,
            "mcp_servers_json": mcp_servers_json,
            "instructions_md": req.instructions_md,
            "skills_dir": req.skills_dir.trim(),
            "routing_rules_md": req.routing_rules_md,
            "agent_roles": validated_roles.iter().map(|role| json!({
                "name": role.name,
                "description": role.description,
            })).collect::<Vec<_>>(),
            "provider_instances": validated_instances.iter().map(|inst| json!({
                "provider_instance_id": inst.provider_instance_id,
                "provider": inst.provider_db,
                "display_name": inst.display_name,
                "default_model": inst.default_model,
                "default_effort": inst.default_effort,
                "config_json": inst.config_json,
                "role_bindings": inst.role_bindings_json,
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

                let existing: Option<(String, String)> = tx
                    .query_row(
                        "SELECT name, directory_name FROM profiles
                         JOIN profile_directories USING (profile_id) WHERE profile_id = ?1",
                        params![profile_id],
                        |row| Ok((row.get(0)?, row.get(1)?)),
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
                if existing.as_ref().is_none_or(|(current, _)| current != name) {
                    let slug = managed_account::profile_slug(name);
                    let mut stmt = tx.prepare("SELECT name FROM profiles WHERE profile_id != ?1")?;
                    for other_name in stmt.query_map([&profile_id], |row| row.get::<_, String>(0))? {
                        let other_name = other_name?;
                        if managed_account::profile_slug(&other_name) == slug {
                            return Err(HostError::InvalidArgument(format!(
                                "profile names '{name}' and '{other_name}' both use the folder name '{slug}'"
                            )));
                        }
                    }
                }

                let profile_directory = if let Some((_, directory)) = existing {
                    let roles_json = serialize_agent_roles(&validated_roles)?;
                    tx.execute(
                        "UPDATE profiles
                         SET name = ?1, gh_config_dir = ?2, git_author_name = ?3,
                             git_author_email = ?4, ssh_command = ?5, instructions_md = ?6,
                             skills_dir = ?7, use_managed_github_config = ?8,
                             agent_roles_json = ?9, routing_rules_md = ?10,
                             github_host = ?11, git_signing_format = ?12, git_signing_key = ?13,
                             mcp_servers_json = ?14, updated_at_ms = ?15
                         WHERE profile_id = ?16",
                        params![
                            name,
                            gh_config_dir,
                            req.git_author_name.trim(),
                            req.git_author_email.trim(),
                            req.ssh_command.trim(),
                            req.instructions_md,
                            req.skills_dir.trim(),
                            req.use_managed_github_config,
                            roles_json,
                            req.routing_rules_md,
                            github_host,
                            git_signing_format,
                            git_signing_key,
                            mcp_servers_json,
                            now,
                            profile_id
                        ],
                    )?;
                    directory
                } else {
                    if !requested_id.is_empty() {
                        return Err(HostError::NotFound(format!(
                            "profile '{requested_id}' was not found"
                        )));
                    }
                    let seeded_roles = if validated_roles.is_empty() {
                        default_agent_roles()
                    } else {
                        validated_roles.clone()
                    };
                    let roles_json = serialize_agent_roles(&seeded_roles)?;
                    tx.execute(
                        "INSERT INTO profiles (
                             profile_id, name, gh_config_dir, git_author_name, git_author_email,
                             ssh_command, instructions_md, skills_dir, use_managed_github_config,
                             agent_roles_json, routing_rules_md, github_host, git_signing_format,
                             git_signing_key, mcp_servers_json, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
                        params![
                            profile_id,
                            name,
                            gh_config_dir,
                            req.git_author_name.trim(),
                            req.git_author_email.trim(),
                            req.ssh_command.trim(),
                            req.instructions_md,
                            req.skills_dir.trim(),
                            req.use_managed_github_config,
                            roles_json,
                            req.routing_rules_md,
                            github_host,
                            git_signing_format,
                            git_signing_key,
                            mcp_servers_json,
                            now,
                            now
                        ],
                    )?;
                    managed_account::reserve_profile_directory(
                        tx, self.workspaces.data_root(), &profile_id, name,
                    )?
                };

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
                    if owner.as_ref().is_some_and(|id| id != &profile_id) {
                        return Err(HostError::InvalidArgument(format!(
                            "provider_instance_id '{instance_id}' belongs to another profile"
                        )));
                    }
                    managed_account::provider_home(
                        self.workspaces.data_root(),
                        &profile_directory,
                        &instance_id,
                        instance.provider_db,
                    )?;

                    if owner.is_some() {
                        tx.execute(
                            "DELETE FROM provider_usage_snapshots
                             WHERE provider_instance_id = ?1
                               AND EXISTS (SELECT 1 FROM provider_instances
                                           WHERE provider_instance_id = ?1 AND provider <> ?2)",
                            params![instance_id, instance.provider_db],
                        )?;
                        tx.execute(
                            "UPDATE provider_instances
                             SET provider = ?1, display_name = ?2, default_model = ?3, default_effort = ?4,
                                 config_json = ?5, role_bindings_json = ?6, updated_at_ms = ?7
                             WHERE provider_instance_id = ?8",
                            params![
                                instance.provider_db,
                                instance.display_name,
                                instance.default_model,
                                instance.default_effort,
                                instance.config_json,
                                instance.role_bindings_json,
                                now,
                                instance_id
                            ],
                        )?;
                    } else {
                        tx.execute(
                            "INSERT INTO provider_instances (
                                 provider_instance_id, profile_id, provider, display_name, default_model,
                                 default_effort, config_json, role_bindings_json, created_at_ms, updated_at_ms
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                            params![
                                instance_id,
                                profile_id,
                                instance.provider_db,
                                instance.display_name,
                                instance.default_model,
                                instance.default_effort,
                                instance.config_json,
                                instance.role_bindings_json,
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
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        let profile = self.get(&profile_id)?;
        // Always reconcile repo-local `.git/config`, including on command_id retries after
        // an earlier post-commit config sync failure (e.g., transient `.git/config.lock`).
        self.sync_profile_git_configs(&profile)?;
        Ok(profile)
    }

    pub fn sync_all_profile_git_configs(&self) {
        let profiles = match self.list() {
            Ok(profiles) => profiles,
            Err(err) => {
                eprintln!(
                    "devcroft-next-host: failed to list profiles for startup Git config sync: {err}"
                );
                return;
            }
        };
        for profile in &profiles {
            if let Err(err) = self.sync_profile_git_configs(profile) {
                self.pending_git_config_sync
                    .lock()
                    .expect("pending git config sync lock")
                    .insert(profile.profile_id.clone());
                eprintln!(
                    "devcroft-next-host: failed to sync Git configs for profile '{}' on startup (will retry on next access): {err}",
                    profile.profile_id
                );
            }
        }
    }

    fn retry_pending_git_config_sync(&self, profile: &Profile) {
        let needs_retry = self
            .pending_git_config_sync
            .lock()
            .expect("pending git config sync lock")
            .contains(&profile.profile_id);
        if !needs_retry {
            return;
        }
        if let Err(err) = self.sync_profile_git_configs(profile) {
            eprintln!(
                "devcroft-next-host: retry Git config sync for profile '{}' failed: {err}",
                profile.profile_id
            );
        }
    }

    pub(crate) fn sync_profile_git_configs(&self, profile: &Profile) -> Result<(), HostError> {
        let identity = ProfileGitIdentity::from_profile(profile);
        let (deleting, committed_creations) = self.host_db.with_conn(|conn| {
            Ok((
                query_pending_workspace_deletion_ids(conn)?,
                query_committed_creation_workspace_ids(conn)?,
            ))
        })?;

        let mut failures: Vec<String> = Vec::new();
        for ws_db in self
            .workspaces
            .open_session_workspaces(&deleting, &committed_creations)?
        {
            let ws_profile = match ws_db.profile_id() {
                Ok(id) => id,
                Err(err) => {
                    failures.push(format!("{}: {err}", ws_db.workspace_dir().display()));
                    continue;
                }
            };
            if ws_profile.as_deref() != Some(profile.profile_id.as_str()) {
                continue;
            }
            let ws_dir = ws_db.workspace_dir().to_path_buf();
            let repo_paths: Vec<PathBuf> = match ws_db.with_conn(|conn| {
                let mut paths = Vec::new();
                let mut repo_stmt = conn.prepare(
                    "SELECT discovery_rel_path FROM workspace_repos WHERE removed_at_ms IS NULL",
                )?;
                for rel in repo_stmt.query_map([], |row| row.get::<_, String>(0))? {
                    paths.push(ws_dir.join(rel?));
                }
                let mut session_stmt = conn.prepare(
                    "SELECT tr.canonical_rel_path
                     FROM session_repos tr
                     JOIN sessions t USING (session_id)
                     WHERE t.cleanup_phase = 'active' AND tr.checkout_phase = 'ready'",
                )?;
                for rel in session_stmt.query_map([], |row| row.get::<_, String>(0))? {
                    paths.push(ws_dir.join(rel?));
                }
                let mut pr_stmt = conn.prepare(
                    "SELECT wr.repo_name, pr.pr_number
                     FROM pull_requests pr
                     JOIN workspace_repos wr USING (workspace_repo_id)",
                )?;
                for row in pr_stmt.query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
                })? {
                    let (repo_name, pr_number) = row?;
                    paths.push(crate::pull_requests::pr_checkout_dir(
                        &ws_dir, &repo_name, pr_number,
                    ));
                }
                Ok(paths)
            }) {
                Ok(paths) => paths,
                Err(err) => {
                    failures.push(format!("{}: {err}", ws_dir.display()));
                    continue;
                }
            };
            for repo_path in repo_paths {
                if let Err(err) = identity.apply_to_repo(&repo_path) {
                    failures.push(format!("{}: {err}", repo_path.display()));
                }
            }
        }
        if failures.is_empty() {
            self.pending_git_config_sync
                .lock()
                .expect("pending git config sync lock")
                .remove(&profile.profile_id);
            Ok(())
        } else {
            self.pending_git_config_sync
                .lock()
                .expect("pending git config sync lock")
                .insert(profile.profile_id.clone());
            Err(HostError::Internal(anyhow::anyhow!(
                "failed to sync local Git config for {} path(s): {}",
                failures.len(),
                failures.join("; ")
            )))
        }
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
                    self.events.publish_host(evt.clone());
                }
                Ok(())
            },
        )?;

        Ok(response)
    }

    pub async fn usage_summary(
        &self,
        profile_id: &str,
        refresh_codex: bool,
    ) -> Result<UsageSummaryResponse, HostError> {
        let profile_id = require_text(profile_id, "profile_id is required")?;
        let profile = self.get(profile_id)?;
        // Refresh before loading snapshots so a failed read keeps the last observation.
        for instance in &profile.provider_instances {
            if refresh_codex && instance.provider == ProviderKind::Codex as i32 {
                let _ = self.refresh_codex_usage(&profile, instance).await;
            }
        }
        let mut entries = self.host_db.with_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT summary_json, updated_at_ms FROM provider_usage_snapshots
                 WHERE provider_instance_id = ?1",
            )?;
            let mut entries = Vec::with_capacity(profile.provider_instances.len());
            for instance in &profile.provider_instances {
                let snapshot: Option<(String, i64)> = stmt
                    .query_row([&instance.provider_instance_id], |row| {
                        Ok((row.get(0)?, row.get(1)?))
                    })
                    .optional()?;
                let (status, summary_json, updated_at_ms) = match snapshot {
                    Some((summary, observed)) => ("observed", summary, observed),
                    None if instance.provider == ProviderKind::Scripted as i32
                        && !instance.config_json.contains("\"mockUsage\"") =>
                    {
                        ("unavailable", String::new(), 0)
                    }
                    None => ("pending", String::new(), 0),
                };
                entries.push(ProviderUsageEntry {
                    provider_instance_id: instance.provider_instance_id.clone(),
                    provider: instance.provider,
                    status: status.into(),
                    summary_json,
                    updated_at_ms,
                });
            }
            Ok(entries)
        })?;
        for (instance, entry) in profile.provider_instances.iter().zip(&mut entries) {
            if instance.provider == ProviderKind::Antigravity as i32
                && self
                    .refresh_antigravity_quota(&profile, instance, entry)
                    .await
                    .is_err()
            {
                entry.status = "unavailable".into();
            }
        }
        Ok(UsageSummaryResponse {
            profile_id: profile.profile_id,
            entries,
        })
    }

    async fn refresh_codex_usage(
        &self,
        profile: &Profile,
        instance: &ProviderInstance,
    ) -> Result<(), HostError> {
        let mut account = managed_account(
            self.workspaces.data_root(),
            profile,
            instance,
            ProviderDriver::Codex,
        )?;
        let _login_lock = lock_account_for_turn(&mut account)?;
        let adapter = CodexAdapter::new();
        if adapter.probe_availability(&account).await.state
            == ProviderAvailabilityState::Authenticated
        {
            let usage = adapter
                .read_usage(&account)
                .await
                .map_err(|e| HostError::FailedPrecondition(e.to_string()))?;
            self.record_usage(&instance.provider_instance_id, ProviderDriver::Codex, usage)?;
        }
        Ok(())
    }

    async fn refresh_antigravity_quota(
        &self,
        profile: &Profile,
        instance: &ProviderInstance,
        entry: &mut ProviderUsageEntry,
    ) -> Result<(), HostError> {
        let root = self.workspaces.data_root();
        let mut account = managed_account(root, profile, instance, ProviderDriver::Antigravity)?;
        let _login_lock = lock_account_for_turn(&mut account)?;
        // Coalesce overlapping reads from the popover and profile settings.
        let slot = self
            .quota_cache
            .lock()
            .expect("quota cache lock")
            .entry(instance.provider_instance_id.clone())
            .or_default()
            .clone();
        let mut cached = slot.lock().await;
        if !cached.as_ref().is_some_and(|q| {
            q.login_generation == account.login_generation
                && q.fetched.elapsed() < Duration::from_secs(10)
                && q.windows
                    .iter()
                    .all(|w| w.resets_at_ms.is_none_or(|reset| reset > now_ms() as u64))
        }) {
            let windows = AntigravityAdapter::new(root.to_path_buf())
                .quota(&account)
                .await
                .map_err(|e| HostError::FailedPrecondition(e.to_string()))?;
            *cached = Some(QuotaReading {
                login_generation: account.login_generation,
                fetched: Instant::now(),
                observed_ms: now_ms(),
                windows,
            });
        }
        let reading = cached.as_ref().expect("refreshed quota");
        let mut usage: ProviderUsage =
            serde_json::from_str(&entry.summary_json).unwrap_or_default();
        usage.windows = Some(reading.windows.clone());
        entry.summary_json = serde_json::to_string(&usage)?;
        entry.status = "observed".into();
        entry.updated_at_ms = reading.observed_ms;
        Ok(())
    }

    pub(crate) fn record_usage(
        &self,
        instance_id: &str,
        driver: ProviderDriver,
        update: ProviderUsage,
    ) -> Result<(), HostError> {
        self.host_db.with_tx(|tx| {
            let json: Option<String> = tx
                .query_row(
                    "SELECT summary_json FROM provider_usage_snapshots WHERE provider_instance_id = ?1",
                    [instance_id],
                    |row| row.get(0),
                )
                .optional()?;
            let mut snapshot: ProviderUsage = json
                .as_deref()
                .map(serde_json::from_str)
                .transpose()?
                .unwrap_or_default();
            snapshot.merge(update);
            tx.execute(
                "INSERT INTO provider_usage_snapshots (provider_instance_id, summary_json, updated_at_ms)
                 SELECT provider_instance_id, ?3, ?4 FROM provider_instances
                 WHERE provider_instance_id = ?1 AND provider = ?2
                 ON CONFLICT(provider_instance_id) DO UPDATE SET
                     summary_json = excluded.summary_json, updated_at_ms = excluded.updated_at_ms",
                params![instance_id, driver.as_str(), serde_json::to_string(&snapshot)?, now_ms()],
            )?;
            Ok(())
        })
    }

    pub async fn list_provider_models(
        self: &Arc<Self>,
        req: ListProviderModelsRequest,
    ) -> Result<ListProviderModelsResponse, HostError> {
        let instance_id = req.provider_instance_id.trim();
        let saved = if instance_id.is_empty() {
            None
        } else {
            Some(
                self.host_db
                    .with_conn(|conn| find_provider(conn, instance_id))?,
            )
        };
        let kind = saved
            .as_ref()
            .map_or(req.provider, |(_, instance)| instance.provider);
        let provider_kind = ProviderKind::try_from(kind).unwrap_or(ProviderKind::Unspecified);
        match provider_kind {
            ProviderKind::Codex | ProviderKind::Claude | ProviderKind::Antigravity => {
                let Some((profile, instance)) = saved else {
                    return Ok(ListProviderModelsResponse {
                        provider: kind,
                        availability_detail:
                            "Save the profile to sign in and discover available models.".into(),
                        ..Default::default()
                    });
                };
                let (cached, receiver) = self.host_db.with_conn(|conn| {
                    let cached = if req.force_refresh {
                        None
                    } else {
                        read_catalog(conn, instance_id)?
                    };
                    if let Some((at, r)) = &cached {
                        let ttl = if r.live && !r.models.is_empty() {
                            MODEL_CACHE_TTL.as_millis() as i64
                        } else {
                            10_000
                        };
                        if (0..ttl).contains(&(now_ms() - at)) {
                            return Ok((cached, None));
                        }
                    }
                    let mut flights = self.model_flights.lock().expect("model flights");
                    if let Some(active) = flights.get(instance_id)
                        && active.provider == kind
                        && active.config == instance.config_json
                        && (!req.force_refresh || active.forced)
                    {
                        return Ok((cached, Some(active.sender.subscribe())));
                    }
                    let (sender, rx) = tokio::sync::watch::channel(None);
                    flights.insert(
                        instance_id.to_owned(),
                        ModelFlight {
                            config: instance.config_json.clone(),
                            provider: kind,
                            forced: req.force_refresh,
                            sender: sender.clone(),
                        },
                    );
                    let manager = self.clone();
                    tokio::spawn(async move {
                        manager
                            .refresh_catalog(profile, instance, provider_kind, sender)
                            .await;
                    });
                    Ok((cached, Some(rx)))
                })?;
                if let Some((_, r)) = cached {
                    return Ok(r);
                }
                let mut rx = receiver.expect("cold catalog has a refresh");
                rx.wait_for(Option::is_some)
                    .await
                    .map_err(|_| HostError::FailedPrecondition("Model discovery stopped".into()))?
                    .clone()
                    .unwrap()
                    .map_err(HostError::FailedPrecondition)
            }
            ProviderKind::Scripted => Ok(ListProviderModelsResponse {
                provider: provider_kind as i32,
                models: vec![
                    ProviderModelInfo {
                        slug: "scripted-v1".to_owned(),
                        display_name: "Scripted Pro".to_owned(),
                        description: "Balanced local mock model (200k context)".to_owned(),
                        is_default: true,
                        default_effort: "medium".to_owned(),
                        supported_efforts: vec![
                            ProviderEffortOption {
                                value: "low".to_owned(),
                                description: "Fast replies with light reasoning".to_owned(),
                            },
                            ProviderEffortOption {
                                value: "medium".to_owned(),
                                description: "Balanced reasoning and speed".to_owned(),
                            },
                            ProviderEffortOption {
                                value: "high".to_owned(),
                                description: "Deeper analysis and thorough edits".to_owned(),
                            },
                            ProviderEffortOption {
                                value: "max".to_owned(),
                                description: "Maximum mock reasoning budget".to_owned(),
                            },
                        ],
                    },
                    ProviderModelInfo {
                        slug: "scripted-fast".to_owned(),
                        display_name: "Scripted Fast".to_owned(),
                        description: "Low-latency local mock model (128k context)".to_owned(),
                        is_default: false,
                        default_effort: "low".to_owned(),
                        supported_efforts: vec![
                            ProviderEffortOption {
                                value: "low".to_owned(),
                                description: "Instant lightweight replies".to_owned(),
                            },
                            ProviderEffortOption {
                                value: "medium".to_owned(),
                                description: "Balanced speed and detail".to_owned(),
                            },
                            ProviderEffortOption {
                                value: "high".to_owned(),
                                description: "Extended verification pass".to_owned(),
                            },
                        ],
                    },
                    ProviderModelInfo {
                        slug: "scripted-reasoning".to_owned(),
                        display_name: "Scripted Deep Think".to_owned(),
                        description: "Large-context local mock reasoning model (1M context)"
                            .to_owned(),
                        is_default: false,
                        default_effort: "high".to_owned(),
                        supported_efforts: vec![
                            ProviderEffortOption {
                                value: "medium".to_owned(),
                                description: "Structured multi-step reasoning".to_owned(),
                            },
                            ProviderEffortOption {
                                value: "high".to_owned(),
                                description: "Deep architectural and security analysis".to_owned(),
                            },
                            ProviderEffortOption {
                                value: "max".to_owned(),
                                description: "Exhaustive reasoning budget".to_owned(),
                            },
                        ],
                    },
                ],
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

    async fn refresh_catalog(
        &self,
        profile: Profile,
        instance: ProviderInstance,
        kind: ProviderKind,
        sender: tokio::sync::watch::Sender<Option<CatalogResult>>,
    ) {
        let result = self.discover_models(profile, &instance, kind).await;
        let id = &instance.provider_instance_id;
        let saved = self.host_db.with_conn(|conn| {
            // A forced refresh can supersede an older discovery. Only its owner
            // may publish the result or remove the current flight.
            let mut flights = self.model_flights.lock().expect("model flights");
            if !flights
                .get(id)
                .is_some_and(|f| f.sender.same_channel(&sender))
            {
                return Ok(false);
            }
            flights.remove(id);
            let Ok(response) = &result else {
                return Ok(false);
            };
            let (_, current) = find_provider(conn, id)?;
            if current.provider != instance.provider || current.config_json != instance.config_json
            {
                return Ok(false);
            }
            write_catalog(conn, id, response)?;
            Ok(true)
        });
        if matches!(saved, Ok(true)) {
            // Clients hydrate from SQLite on connect. Replaying old invalidations
            // would cause a redundant read for every historical refresh.
            self.events.publish_host(EventEnvelope {
                scope: "host:profiles".into(),
                kind: "profile_models_updated".into(),
                payload_json: json!({"provider_instance_id": id}).to_string(),
                ..Default::default()
            });
        }
        sender.send_replace(Some(saved.and(result).map_err(|e| e.to_string())));
    }

    async fn discover_models(
        &self,
        profile: Profile,
        instance: &ProviderInstance,
        provider_kind: ProviderKind,
    ) -> Result<ListProviderModelsResponse, HostError> {
        let driver = match provider_kind {
            ProviderKind::Antigravity => ProviderDriver::Antigravity,
            ProviderKind::Claude => ProviderDriver::Claude,
            _ => ProviderDriver::Codex,
        };
        let account = managed_account(self.workspaces.data_root(), &profile, instance, driver)?;
        let response = match driver {
            ProviderDriver::Antigravity => {
                let adapter = AntigravityAdapter::new(self.workspaces.data_root().to_path_buf());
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
                            models: models.into_iter().map(runtime_model_to_proto).collect(),
                            live: true,
                            note: String::new(),
                            availability: ProviderAvailability::Authenticated as i32,
                            availability_detail: String::new(),
                        },
                        Err(err) => {
                            let msg = format!("{err:#}");
                            let is_signed_out = msg.to_lowercase().contains("authentication")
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
                                    "Antigravity account is signed out for this profile.".to_owned()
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
                let (state, models) = match adapter.discover_models(&account).await {
                    Ok((state, models)) => (state, Ok(models)),
                    Err(err) if adapter.resolve_binary().is_err() => {
                        (ProviderAvailabilityState::MissingBinary, Err(err))
                    }
                    Err(err) => (ProviderAvailabilityState::Unavailable, Err(err)),
                };
                let detail = if state == ProviderAvailabilityState::SignedOut {
                    "Claude account is signed out for this profile.".into()
                } else {
                    models
                        .as_ref()
                        .err()
                        .map(|e| format!("{e:#}"))
                        .unwrap_or_default()
                };
                let mut r = build_probe_response(
                    provider_kind,
                    ProviderAvailabilityReport { state, detail },
                    models,
                );
                r.live = state == ProviderAvailabilityState::Authenticated;
                r
            }
            _ => {
                let adapter = CodexAdapter::new();
                let avail = adapter.probe_availability(&account).await;
                if !matches!(avail.state, ProviderAvailabilityState::Authenticated) {
                    ListProviderModelsResponse {
                        provider: provider_kind as i32,
                        models: Vec::new(),
                        live: false,
                        note: avail.detail.clone(),
                        availability: availability_to_proto(avail.state) as i32,
                        availability_detail: avail.detail,
                    }
                } else {
                    build_probe_response(provider_kind, avail, adapter.list_models(&account).await)
                }
            }
        };

        Ok(response)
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
        let cached = self
            .host_db
            .with_conn(|conn| read_catalog(conn, &instance.provider_instance_id))?
            .filter(|(at, _)| now_ms() - at < MODEL_CACHE_TTL.as_millis() as i64)
            .map(|(_, r)| r);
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
    default_model: String,
    default_effort: String,
    config_json: String,
    role_bindings_json: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredAgentRole {
    name: String,
    #[serde(default)]
    description: String,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct StoredRoleBinding {
    role: String,
    #[serde(default)]
    model: String,
    #[serde(default)]
    effort: String,
}

pub fn default_agent_roles() -> Vec<AgentRole> {
    vec![
        AgentRole {
            name: "worker".to_owned(),
            description: "Normal day-to-day implementation".to_owned(),
        },
        AgentRole {
            name: "expert-worker".to_owned(),
            description: "Complex or security-sensitive implementation".to_owned(),
        },
        AgentRole {
            name: "reviewer".to_owned(),
            description: "Normal day-to-day code review".to_owned(),
        },
        AgentRole {
            name: "expert-reviewer".to_owned(),
            description: "Complex, security-sensitive, or architectural review".to_owned(),
        },
    ]
}

fn validate_agent_roles(inputs: &[AgentRole]) -> Result<Vec<AgentRole>, HostError> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(inputs.len());
    for role in inputs {
        let name = role.name.trim();
        if name.is_empty() {
            return Err(HostError::InvalidArgument(
                "agent role name is required".to_owned(),
            ));
        }
        if name.len() > 64 || name.chars().any(|ch| ch.is_control()) {
            return Err(HostError::InvalidArgument(format!(
                "invalid agent role name '{name}'"
            )));
        }
        let key = name.to_ascii_lowercase();
        if !seen.insert(key) {
            return Err(HostError::InvalidArgument(format!(
                "duplicate agent role '{name}'"
            )));
        }
        out.push(AgentRole {
            name: name.to_owned(),
            description: role.description.trim().to_owned(),
        });
    }
    Ok(out)
}

fn validate_role_bindings(inputs: &[AgentRoleBinding]) -> Result<Vec<AgentRoleBinding>, HostError> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for binding in inputs {
        let role = binding.role.trim();
        if role.is_empty() {
            return Err(HostError::InvalidArgument(
                "role binding requires a role name".to_owned(),
            ));
        }
        let model = binding.model.trim();
        let effort = binding.effort.trim();
        if model.is_empty() && effort.is_empty() {
            continue;
        }
        let key = role.to_ascii_lowercase();
        if !seen.insert(key) {
            return Err(HostError::InvalidArgument(format!(
                "duplicate role binding for '{role}'"
            )));
        }
        out.push(AgentRoleBinding {
            role: role.to_owned(),
            model: model.to_owned(),
            effort: effort.to_owned(),
        });
    }
    Ok(out)
}

fn serialize_agent_roles(roles: &[AgentRole]) -> Result<String, HostError> {
    let stored: Vec<StoredAgentRole> = roles
        .iter()
        .map(|r| StoredAgentRole {
            name: r.name.clone(),
            description: r.description.clone(),
        })
        .collect();
    serde_json::to_string(&stored).map_err(|err| HostError::Internal(err.into()))
}

fn deserialize_agent_roles(raw: &str) -> Vec<AgentRole> {
    serde_json::from_str::<Vec<StoredAgentRole>>(raw)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| !r.name.trim().is_empty())
        .map(|r| AgentRole {
            name: r.name,
            description: r.description,
        })
        .collect()
}

fn serialize_role_bindings(bindings: &[AgentRoleBinding]) -> Result<String, HostError> {
    let stored: Vec<StoredRoleBinding> = bindings
        .iter()
        .map(|b| StoredRoleBinding {
            role: b.role.clone(),
            model: b.model.clone(),
            effort: b.effort.clone(),
        })
        .collect();
    serde_json::to_string(&stored).map_err(|err| HostError::Internal(err.into()))
}

fn deserialize_role_bindings(raw: &str) -> Vec<AgentRoleBinding> {
    serde_json::from_str::<Vec<StoredRoleBinding>>(raw)
        .unwrap_or_default()
        .into_iter()
        .filter(|b| {
            !b.role.trim().is_empty() && (!b.model.trim().is_empty() || !b.effort.trim().is_empty())
        })
        .map(|b| AgentRoleBinding {
            role: b.role,
            model: b.model,
            effort: b.effort,
        })
        .collect()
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
        let validated_bindings = validate_role_bindings(&input.role_bindings)?;
        let role_bindings_json = serialize_role_bindings(&validated_bindings)?;
        out.push(ValidatedInstance {
            provider_instance_id: instance_id,
            provider_db,
            display_name,
            default_model: input.default_model.trim().to_owned(),
            default_effort: input.default_effort.trim().to_owned(),
            config_json,
            role_bindings_json,
        });
    }
    Ok(out)
}

fn validate_github_host(raw: &str) -> Result<String, HostError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let host = trimmed.to_ascii_lowercase();
    if host.len() > 253
        || host.starts_with('.')
        || host.ends_with('.')
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
    {
        return Err(HostError::InvalidArgument(format!(
            "Invalid GitHub host '{trimmed}'. Enter a hostname such as github.com or github.company.com."
        )));
    }
    Ok(host)
}

fn validate_git_signing_format(raw: &str) -> Result<String, HostError> {
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "" | "openpgp" | "ssh" | "x509" => Ok(trimmed),
        _ => Err(HostError::InvalidArgument(format!(
            "Unsupported git_signing_format '{trimmed}'. Expected openpgp, ssh, or x509."
        ))),
    }
}

fn validate_git_signing_key(raw: &str) -> Result<String, HostError> {
    let trimmed = raw.trim();
    if trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(HostError::InvalidArgument(
            "git_signing_key must not contain control characters.".into(),
        ));
    }
    Ok(trimmed.to_owned())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub(crate) struct CustomMcpServerConfig {
    pub name: String,
    #[serde(default = "default_mcp_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bearer_token_env_var: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub http_headers: BTreeMap<String, String>,
}

fn default_mcp_enabled() -> bool {
    true
}

fn validate_mcp_servers_json(raw: &str) -> Result<String, HostError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok("[]".to_owned());
    }
    let parsed: Vec<CustomMcpServerConfig> = serde_json::from_str(trimmed)
        .map_err(|err| HostError::InvalidArgument(format!("invalid mcp_servers_json: {err}")))?;
    let mut seen = HashSet::new();
    let mut normalized = Vec::with_capacity(parsed.len());
    for mut server in parsed {
        server.name = server.name.trim().to_owned();
        if server.name.is_empty()
            || server.name.len() > 64
            || !server
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(HostError::InvalidArgument(format!(
                "Invalid MCP server name '{}'. Use 1-64 ASCII letters, digits, '-' or '_'.",
                server.name
            )));
        }
        let lower = server.name.to_ascii_lowercase();
        if lower == "devcroft" {
            return Err(HostError::InvalidArgument(
                "MCP server name 'devcroft' is reserved for Devcroft's built-in server.".into(),
            ));
        }
        if !seen.insert(lower) {
            return Err(HostError::InvalidArgument(format!(
                "Duplicate MCP server name '{}'.",
                server.name
            )));
        }
        server.command = server
            .command
            .map(|c| c.trim().to_owned())
            .filter(|c| !c.is_empty());
        server.url = server
            .url
            .map(|u| u.trim().to_owned())
            .filter(|u| !u.is_empty());
        server.bearer_token_env_var = server
            .bearer_token_env_var
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        match (&server.command, &server.url) {
            (Some(_), Some(_)) => {
                return Err(HostError::InvalidArgument(format!(
                    "MCP server '{}' cannot set both command and url.",
                    server.name
                )));
            }
            (None, None) => {
                return Err(HostError::InvalidArgument(format!(
                    "MCP server '{}' must set either command (stdio) or url (http).",
                    server.name
                )));
            }
            (None, Some(url)) if !url.starts_with("http://") && !url.starts_with("https://") => {
                return Err(HostError::InvalidArgument(format!(
                    "MCP server '{}' url must start with http:// or https://.",
                    server.name
                )));
            }
            _ => {}
        }
        normalized.push(server);
    }
    serde_json::to_string(&normalized)
        .map_err(|err| HostError::Internal(anyhow::anyhow!("serialize mcp_servers_json: {err}")))
}

fn resolve_mcp_command_path(command: &str) -> Option<PathBuf> {
    let path = Path::new(command);
    if path.is_absolute() {
        return Some(path.to_path_buf());
    }
    let env_path = std::env::var_os("PATH").unwrap_or_default();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    std::env::split_paths(&env_path)
        .chain(home.into_iter().flat_map(|home| {
            [
                home.join(".local/bin"),
                home.join(".local/share/mise/shims"),
            ]
        }))
        .chain([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ])
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(command))
        .find(|candidate| {
            use std::os::unix::fs::PermissionsExt;
            candidate
                .metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

pub(crate) fn parse_profile_mcp_servers(raw: &str) -> Vec<McpServerSpec> {
    let Ok(configs) = serde_json::from_str::<Vec<CustomMcpServerConfig>>(raw) else {
        return Vec::new();
    };
    configs
        .into_iter()
        .filter(|cfg| cfg.enabled)
        .map(|cfg| {
            let resolved_command = cfg.command.map(|cmd| {
                resolve_mcp_command_path(&cmd)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or(cmd)
            });
            McpServerSpec {
                name: cfg.name,
                trusted_tools: Vec::new(),
                command: resolved_command,
                args: cfg.args,
                env: cfg.env,
                url: cfg.url,
                bearer_token_env_var: cfg.bearer_token_env_var,
                http_headers: cfg.http_headers,
            }
        })
        .collect()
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

fn find_provider(
    conn: &Connection,
    instance_id: &str,
) -> Result<(Profile, ProviderInstance), HostError> {
    let owner: Option<String> = conn
        .query_row(
            "SELECT profile_id FROM provider_instances WHERE provider_instance_id = ?1",
            params![instance_id],
            |row| row.get(0),
        )
        .optional()?;
    let profile = owner
        .as_deref()
        .map(|id| load_profile(conn, id))
        .transpose()?
        .flatten();
    profile
        .and_then(|profile| {
            let instance = profile
                .provider_instances
                .iter()
                .find(|p| p.provider_instance_id == instance_id)?
                .clone();
            Some((profile, instance))
        })
        .ok_or_else(|| HostError::NotFound("Provider instance was not found.".into()))
}

fn load_profile(conn: &Connection, profile_id: &str) -> Result<Option<Profile>, HostError> {
    let profile = conn
        .query_row(
            "SELECT profile_id, name, gh_config_dir, git_author_name, git_author_email,
                    ssh_command, instructions_md, skills_dir, created_at_ms, updated_at_ms,
                    directory_name, use_managed_github_config, agent_roles_json, routing_rules_md,
                    github_host, git_signing_format, git_signing_key, mcp_servers_json
             FROM profiles
             JOIN profile_directories USING (profile_id)
             WHERE profile_id = ?1",
            params![profile_id],
            |row| {
                let agent_roles_json: String = row.get(12)?;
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
                    directory_name: row.get(10)?,
                    use_managed_github_config: row.get(11)?,
                    agent_roles: deserialize_agent_roles(&agent_roles_json),
                    routing_rules_md: row.get(13)?,
                    github_host: row.get(14)?,
                    git_signing_format: row.get(15)?,
                    git_signing_key: row.get(16)?,
                    mcp_servers_json: row.get(17)?,
                })
            },
        )
        .optional()?;
    let Some(mut profile) = profile else {
        return Ok(None);
    };

    let mut stmt = conn.prepare(
        "SELECT provider_instance_id, profile_id, provider, display_name, default_model,
                default_effort, config_json, role_bindings_json, created_at_ms, updated_at_ms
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
        let role_bindings_json: String = row.get(7)?;
        profile.provider_instances.push(ProviderInstance {
            provider_instance_id: row.get(0)?,
            profile_id: row.get(1)?,
            provider: provider as i32,
            display_name: row.get(3)?,
            default_model: row.get(4)?,
            default_effort: row.get(5)?,
            config_json: row.get(6)?,
            role_bindings: deserialize_role_bindings(&role_bindings_json),
            created_at_ms: row.get(8)?,
            updated_at_ms: row.get(9)?,
        });
    }
    Ok(Some(profile))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_save_and_login_skip_only_task_only_workspaces() {
        let dir = tempfile::tempdir().unwrap();
        let host_db = Arc::new(HostDb::open(dir.path()).unwrap());
        let workspaces = Arc::new(WorkspaceRegistry::new(
            dir.path().to_path_buf(),
            host_db.clone(),
        ));
        let old_dir = workspaces.workspace_dir("old").unwrap();
        let db = crate::db::open_sqlite(&old_dir.join(crate::db::WORKSPACE_DB_FILE)).unwrap();
        crate::db::apply_migration(&db, 1, "CREATE TABLE task_repos(task_id TEXT)").unwrap();
        crate::db::apply_migration(&db, 2, "").unwrap();

        let manager = ProfileManager::new(host_db, workspaces, EventBus::new());
        let profile = manager
            .upsert(UpsertProfileRequest {
                command_id: "save".into(),
                name: "Personal".into(),
                provider_instances: vec![ProviderInstanceInput {
                    provider: ProviderKind::Codex as i32,
                    display_name: "Codex".into(),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .unwrap();
        let login = || {
            manager.provider_login(
                &profile.profile_id,
                &profile.provider_instances[0].provider_instance_id,
            )
        };
        drop(login().unwrap());
        assert!(matches!(
            manager.delete(DeleteProfileRequest {
                command_id: "delete".into(),
                profile_id: profile.profile_id.clone(),
            }),
            Err(HostError::FailedPrecondition(_))
        ));

        // A damaged database without the old schema must still block both checks.
        db.execute_batch("DROP TABLE task_repos").unwrap();
        assert!(matches!(login(), Err(HostError::FailedPrecondition(_))));
        assert!(matches!(
            manager.sync_profile_git_configs(&profile),
            Err(HostError::FailedPrecondition(_))
        ));
    }

    #[tokio::test]
    async fn persisted_catalog_is_returned_before_refresh_and_invalidated_per_instance() {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let db = Arc::new(HostDb::open(dir.path()).unwrap());
            let registry = Arc::new(WorkspaceRegistry::new(dir.path().to_owned(), db.clone()));
            Arc::new(ProfileManager::new(db, registry, EventBus::new()))
        };
        let manager = open();
        let profile = manager
            .upsert(UpsertProfileRequest {
                command_id: "create".into(),
                name: "Personal".into(),
                provider_instances: ["First", "Second"]
                    .map(|name| ProviderInstanceInput {
                        provider: ProviderKind::Codex as i32,
                        display_name: name.into(),
                        ..Default::default()
                    })
                    .to_vec(),
                ..Default::default()
            })
            .unwrap();
        let first = &profile.provider_instances[0].provider_instance_id;
        let second = &profile.provider_instances[1].provider_instance_id;
        let catalog = ListProviderModelsResponse {
            provider: ProviderKind::Codex as i32,
            live: true,
            models: vec![ProviderModelInfo {
                slug: "persisted".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        manager.host_db.with_tx(|tx| {
            write_catalog(tx,first,&catalog)?;
            write_catalog(tx,second,&catalog)?;
            tx.execute("UPDATE provider_instances SET config_json = '{\"changed\":true}' WHERE provider_instance_id = ?1",[second])?;
            assert!(read_catalog(tx,second)?.is_none());
            Ok(())
        }).unwrap();
        drop(manager);
        let manager = open();
        let mut events = manager.events.subscribe_host();
        let request = ListProviderModelsRequest {
            provider_instance_id: first.clone(),
            ..Default::default()
        };
        assert_eq!(
            manager.list_provider_models(request.clone()).await.unwrap(),
            catalog
        );
        assert!(manager.model_flights.lock().unwrap().is_empty());
        manager
            .host_db
            .with_conn(|conn| {
                conn.execute("UPDATE provider_model_catalogs SET fetched_at_ms = 0", [])?;
                Ok(())
            })
            .unwrap();
        for _ in 0..2 {
            assert_eq!(
                manager.list_provider_models(request.clone()).await.unwrap(),
                catalog
            );
        }
        assert_eq!(manager.model_flights.lock().unwrap().len(), 1);
        let evt = tokio::time::timeout(Duration::from_secs(3), events.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(evt.kind, "profile_models_updated");
        assert!(evt.payload_json.contains(first));
        // This disposable account has no credentials.
        let refreshed = manager.list_provider_models(request).await.unwrap();
        assert!(!refreshed.live);
        assert!(refreshed.models.is_empty());
    }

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

        let instance = manager
            .upsert(UpsertProfileRequest {
                command_id: "save".into(),
                name: "Personal".into(),
                provider_instances: vec![ProviderInstanceInput {
                    provider: ProviderKind::Antigravity as i32,
                    display_name: "Antigravity".into(),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .unwrap()
            .provider_instances
            .remove(0);
        // Without a cached catalog, explicit overrides pass through.
        assert!(
            manager
                .validate_model_override(&instance, "unknown-model", "unknown-model", "ultra")
                .is_ok()
        );

        // Populate cached catalog with one configurable model and one fixed-effort model.
        manager
            .host_db
            .with_conn(|conn| {
                write_catalog(
                    conn,
                    &instance.provider_instance_id,
                    &ListProviderModelsResponse {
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
                )
            })
            .unwrap();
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

    #[test]
    fn profile_agent_roles_seed_defaults_and_persist_provider_bindings() {
        let dir = tempfile::tempdir().expect("tempdir");
        let host_db = Arc::new(HostDb::open(dir.path()).expect("open host db"));
        let workspaces = Arc::new(WorkspaceRegistry::new(
            dir.path().to_path_buf(),
            host_db.clone(),
        ));
        let events = EventBus::new();
        let manager = ProfileManager::new(host_db, workspaces, events);

        // Creating a profile without explicit agent_roles seeds the 4 defaults.
        let created = manager
            .upsert(UpsertProfileRequest {
                command_id: "cmd-create-1".to_owned(),
                name: "Personal".to_owned(),
                provider_instances: vec![ProviderInstanceInput {
                    provider: ProviderKind::Claude as i32,
                    display_name: "Claude".to_owned(),
                    default_model: "claude-opus-4-6".to_owned(),
                    default_effort: "high".to_owned(),
                    role_bindings: vec![
                        AgentRoleBinding {
                            role: "worker".to_owned(),
                            model: "claude-sonnet-4-6".to_owned(),
                            effort: "medium".to_owned(),
                        },
                        // Blank binding should be stripped so it falls back cleanly.
                        AgentRoleBinding {
                            role: "reviewer".to_owned(),
                            model: String::new(),
                            effort: String::new(),
                        },
                    ],
                    ..Default::default()
                }],
                ..Default::default()
            })
            .expect("create profile");

        let role_names: Vec<&str> = created
            .agent_roles
            .iter()
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(
            role_names,
            vec!["worker", "expert-worker", "reviewer", "expert-reviewer"]
        );
        assert_eq!(created.provider_instances.len(), 1);
        assert_eq!(created.provider_instances[0].role_bindings.len(), 1);
        assert_eq!(
            created.provider_instances[0].role_bindings[0].role,
            "worker"
        );
        assert_eq!(
            created.provider_instances[0].role_bindings[0].model,
            "claude-sonnet-4-6"
        );

        // Updating with a custom role and custom routing_rules_md persists both.
        let mut custom_roles = created.agent_roles.clone();
        custom_roles.push(AgentRole {
            name: "docs-writer".to_owned(),
            description: "Documentation updates".to_owned(),
        });
        let updated = manager
            .upsert(UpsertProfileRequest {
                command_id: "cmd-update-1".to_owned(),
                profile_id: created.profile_id.clone(),
                name: created.name.clone(),
                agent_roles: custom_roles,
                routing_rules_md: "Use docs-writer for README edits.".to_owned(),
                provider_instances: vec![ProviderInstanceInput {
                    provider_instance_id: created.provider_instances[0]
                        .provider_instance_id
                        .clone(),
                    provider: ProviderKind::Claude as i32,
                    display_name: "Claude".to_owned(),
                    default_model: "claude-opus-4-6".to_owned(),
                    default_effort: "high".to_owned(),
                    role_bindings: vec![AgentRoleBinding {
                        role: "docs-writer".to_owned(),
                        model: "claude-haiku-4-5".to_owned(),
                        effort: "low".to_owned(),
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            })
            .expect("update profile");

        assert_eq!(updated.agent_roles.len(), 5);
        assert_eq!(updated.agent_roles[4].name, "docs-writer");
        assert_eq!(
            updated.routing_rules_md,
            "Use docs-writer for README edits."
        );
        assert_eq!(updated.provider_instances[0].role_bindings.len(), 1);
        assert_eq!(
            updated.provider_instances[0].role_bindings[0].role,
            "docs-writer"
        );

        // Duplicate roles (case-insensitive) are rejected.
        let dup_err = manager.upsert(UpsertProfileRequest {
            command_id: "cmd-dup-role".to_owned(),
            profile_id: created.profile_id.clone(),
            name: created.name.clone(),
            agent_roles: vec![
                AgentRole {
                    name: "worker".to_owned(),
                    description: String::new(),
                },
                AgentRole {
                    name: "WORKER".to_owned(),
                    description: String::new(),
                },
            ],
            ..Default::default()
        });
        assert!(dup_err.is_err());
    }

    #[test]
    fn custom_mcp_servers_validate_and_convert_enabled_entries() {
        assert_eq!(validate_mcp_servers_json("").unwrap(), "[]");
        assert!(
            validate_mcp_servers_json(r#"[{"name":"devcroft","command":"npx"}]"#).is_err(),
            "reserved devcroft name must be rejected"
        );
        assert!(
            validate_mcp_servers_json(
                r#"[{"name":"fs","command":"npx"},{"name":"FS","url":"https://example.com"}]"#
            )
            .is_err(),
            "duplicate server names must be rejected"
        );
        assert!(
            validate_mcp_servers_json(r#"[{"name":"bad","url":"ftp://example.com"}]"#).is_err(),
            "non-http URLs must be rejected"
        );

        let valid = validate_mcp_servers_json(
            r#"[
                {"name":"fs","enabled":true,"command":"npx","args":["-y","server-fs"],"env":{"ROOT":"/tmp"}},
                {"name":"disabled-one","enabled":false,"command":"node"},
                {"name":"docs","enabled":true,"url":"https://mcp.example.com/mcp","http_headers":{"X-Api":"1"}}
            ]"#,
        )
        .unwrap();
        let specs = parse_profile_mcp_servers(&valid);
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].name, "fs");
        assert!(
            specs[0]
                .command
                .as_deref()
                .is_some_and(|c| c == "npx" || c.ends_with("/npx")),
            "expected npx or resolved absolute path, got {:?}",
            specs[0].command
        );
        assert_eq!(specs[0].args, vec!["-y", "server-fs"]);
        assert_eq!(specs[0].env.get("ROOT").map(String::as_str), Some("/tmp"));
        assert!(specs[0].trusted_tools.is_empty());
        assert_eq!(specs[1].name, "docs");
        assert_eq!(specs[1].url.as_deref(), Some("https://mcp.example.com/mcp"));
        assert_eq!(
            specs[1].http_headers.get("X-Api").map(String::as_str),
            Some("1")
        );

        // PATH-based stdio commands (e.g. `sh`) resolve to absolute executables for Antigravity.
        let sh_json =
            validate_mcp_servers_json(r#"[{"name":"shell-mcp","command":"sh"}]"#).unwrap();
        let sh_specs = parse_profile_mcp_servers(&sh_json);
        assert_eq!(sh_specs.len(), 1);
        assert!(
            Path::new(sh_specs[0].command.as_deref().unwrap()).is_absolute(),
            "expected absolute resolved path for sh, got {:?}",
            sh_specs[0].command
        );
    }
}
