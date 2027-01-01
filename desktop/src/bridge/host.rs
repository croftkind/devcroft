use super::clipboard::DraftFileDto;
use super::{
    client::*,
    env::{binary_exists, run_git_config},
};
use devcroft_client::Paths;
use devcroft_protocol::v1::{
    DataDirectoryInfo, DeleteProfileRequest, GetDataDirectoryRequest, GetGitHubAccountRequest,
    GetUsageSummaryRequest, ListProfilesRequest, ListProviderModelsRequest,
    ListProviderModelsResponse, Profile, ProviderAvailability, ProviderEffortOption,
    ProviderInstance, ProviderInstanceInput, ProviderKind, ProviderModelInfo, ProviderUsageEntry,
    SetDataDirectoryRequest, UpsertProfileRequest,
};
use nsh_core::prelude::*;
use std::{
    env,
    path::{Path, PathBuf},
};

#[derive(JsObject)]
pub struct ConnectionDto {
    pub host_id: String,
    pub channel: String,
    pub protocol_major: u32,
    pub checkout_strategy: String,
    pub data_dir: String,
    pub data_dir_overridden_by_env: bool,
    pub host_update_available: bool,
    pub dev_mode: bool,
    pub host_log_path: String,
}

#[derive(JsObject)]
pub struct DataDirectoryInfoDto {
    pub active_dir: String,
    pub saved_dir: String,
    pub default_dir: String,
    pub overridden_by_env: bool,
    pub restart_required: bool,
}

#[derive(JsObject)]
pub struct EnvironmentInfoDto {
    pub git_user_name: String,
    pub git_user_email: String,
    pub codex_available: bool,
    pub claude_available: bool,
    pub antigravity_available: bool,
    pub opencode_available: bool,
    pub default_codex_home: String,
    pub default_claude_dir: String,
    pub default_gh_config_dir: String,
}

#[derive(JsObject)]
pub struct ProviderInstanceDto {
    pub provider_instance_id: String,
    pub profile_id: String,
    pub provider: String,
    pub display_name: String,
    pub default_model: String,
    pub default_effort: String,
    pub config_json: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(JsObject)]
pub struct ProviderUsageEntryDto {
    pub provider_instance_id: String,
    pub status: String,
    pub summary_json: String,
    pub updated_at_ms: i64,
}

impl From<ProviderUsageEntry> for ProviderUsageEntryDto {
    fn from(entry: ProviderUsageEntry) -> Self {
        Self {
            provider_instance_id: entry.provider_instance_id,
            status: entry.status,
            summary_json: entry.summary_json,
            updated_at_ms: entry.updated_at_ms,
        }
    }
}

#[derive(JsObject)]
pub struct ProviderInstanceInputDto {
    pub provider_instance_id: String,
    pub provider: String,
    pub display_name: String,
    pub default_model: String,
    pub default_effort: String,
    pub config_json: String,
}

#[derive(JsObject)]
pub struct ProviderEffortOptionDto {
    pub value: String,
    pub description: String,
}

#[derive(JsObject)]
pub struct ProviderModelInfoDto {
    pub slug: String,
    pub display_name: String,
    pub description: String,
    pub is_default: bool,
    pub default_effort: String,
    pub supported_efforts: Vec<ProviderEffortOptionDto>,
}

#[derive(JsObject)]
pub struct ProviderModelsResultDto {
    pub provider: String,
    pub models: Vec<ProviderModelInfoDto>,
    pub live: bool,
    pub note: String,
    pub availability: String,
    pub availability_detail: String,
}

#[derive(JsObject)]
pub struct ProfileDto {
    pub profile_id: String,
    pub name: String,
    pub gh_config_dir: String,
    pub use_managed_github_config: bool,
    pub github_host: String,
    pub git_author_name: String,
    pub git_author_email: String,
    pub ssh_command: String,
    pub git_signing_format: String,
    pub git_signing_key: String,
    pub mcp_servers_json: String,
    pub handoff_model: String,
    pub instructions_md: String,
    pub skills_dir: String,
    pub provider_instances: Vec<ProviderInstanceDto>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl From<DataDirectoryInfo> for DataDirectoryInfoDto {
    fn from(info: DataDirectoryInfo) -> Self {
        Self {
            active_dir: info.active_dir,
            saved_dir: info.saved_dir,
            default_dir: info.default_dir,
            overridden_by_env: info.overridden_by_env,
            restart_required: info.restart_required,
        }
    }
}

fn provider_kind_str(kind: i32) -> String {
    match ProviderKind::try_from(kind).unwrap_or(ProviderKind::Unspecified) {
        ProviderKind::Codex => "codex".into(),
        ProviderKind::Claude => "claude".into(),
        ProviderKind::Antigravity => "antigravity".into(),
        ProviderKind::Opencode => "opencode".into(),
        ProviderKind::Scripted => "scripted".into(),
        ProviderKind::Unspecified => "unspecified".into(),
    }
}

fn parse_provider_kind(kind: &str) -> i32 {
    match kind {
        "codex" => ProviderKind::Codex as i32,
        "claude" => ProviderKind::Claude as i32,
        "antigravity" => ProviderKind::Antigravity as i32,
        "opencode" => ProviderKind::Opencode as i32,
        "scripted" => ProviderKind::Scripted as i32,
        _ => ProviderKind::Unspecified as i32,
    }
}

impl From<ProviderInstance> for ProviderInstanceDto {
    fn from(inst: ProviderInstance) -> Self {
        Self {
            provider_instance_id: inst.provider_instance_id,
            profile_id: inst.profile_id,
            provider: provider_kind_str(inst.provider),
            display_name: inst.display_name,
            default_model: inst.default_model,
            default_effort: inst.default_effort,
            config_json: inst.config_json,
            created_at_ms: inst.created_at_ms,
            updated_at_ms: inst.updated_at_ms,
        }
    }
}

impl From<ProviderEffortOption> for ProviderEffortOptionDto {
    fn from(opt: ProviderEffortOption) -> Self {
        Self {
            value: opt.value,
            description: opt.description,
        }
    }
}

impl From<ProviderModelInfo> for ProviderModelInfoDto {
    fn from(model: ProviderModelInfo) -> Self {
        Self {
            slug: model.slug,
            display_name: model.display_name,
            description: model.description,
            is_default: model.is_default,
            default_effort: model.default_effort,
            supported_efforts: model
                .supported_efforts
                .into_iter()
                .map(ProviderEffortOptionDto::from)
                .collect(),
        }
    }
}

fn provider_availability_str(v: i32) -> String {
    match ProviderAvailability::try_from(v).unwrap_or(ProviderAvailability::Unspecified) {
        ProviderAvailability::Authenticated => "authenticated",
        ProviderAvailability::SignedOut => "signed_out",
        ProviderAvailability::MissingBinary => "missing_binary",
        ProviderAvailability::UnsupportedMode => "unsupported_mode",
        ProviderAvailability::Unavailable => "unavailable",
        ProviderAvailability::Unspecified => "unspecified",
    }
    .to_owned()
}

impl From<ListProviderModelsResponse> for ProviderModelsResultDto {
    fn from(resp: ListProviderModelsResponse) -> Self {
        Self {
            provider: provider_kind_str(resp.provider),
            models: resp
                .models
                .into_iter()
                .map(ProviderModelInfoDto::from)
                .collect(),
            live: resp.live,
            note: resp.note,
            availability: provider_availability_str(resp.availability),
            availability_detail: resp.availability_detail,
        }
    }
}

impl From<Profile> for ProfileDto {
    fn from(profile: Profile) -> Self {
        Self {
            profile_id: profile.profile_id,
            name: profile.name,
            gh_config_dir: profile.gh_config_dir,
            use_managed_github_config: profile.use_managed_github_config,
            github_host: profile.github_host,
            git_author_name: profile.git_author_name,
            git_author_email: profile.git_author_email,
            ssh_command: profile.ssh_command,
            git_signing_format: profile.git_signing_format,
            git_signing_key: profile.git_signing_key,
            mcp_servers_json: profile.mcp_servers_json,
            handoff_model: profile.handoff_model,
            instructions_md: profile.instructions_md,
            skills_dir: profile.skills_dir,
            provider_instances: profile
                .provider_instances
                .into_iter()
                .map(ProviderInstanceDto::from)
                .collect(),
            created_at_ms: profile.created_at_ms,
            updated_at_ms: profile.updated_at_ms,
        }
    }
}

#[derive(JsObject)]
pub struct AppGetUsageSummaryInput {
    pub profile_id: String,
    pub refresh_codex: bool,
    pub provider_instance_id: String,
}

#[derive(JsObject)]
pub struct AppUpsertProfileInput {
    pub profile_id: String,
    pub name: String,
    pub gh_config_dir: String,
    pub git_author_name: String,
    pub git_author_email: String,
    pub ssh_command: String,
    pub instructions_md: String,
    pub skills_dir: String,
    pub provider_instances: Vec<ProviderInstanceInputDto>,
    pub use_managed_github_config: bool,
    pub github_host: String,
    pub git_signing_format: String,
    pub git_signing_key: String,
    pub mcp_servers_json: String,
    pub handoff_model: String,
}

#[derive(JsObject)]
pub struct AppDeleteProfileInput {
    pub profile_id: String,
}

#[derive(JsObject)]
pub struct AppListProviderModelsInput {
    pub provider_instance_id: String,
    pub provider: String,
    pub force_refresh: bool,
}

#[derive(JsObject)]
pub struct AppOpenExternalEditorInput {
    pub editor: String,
    pub workspace_id: String,
    pub rel_path: String,
}

#[derive(JsObject)]
pub struct AppSavePastedImageInput {
    pub mime: String,
    pub data: Vec<u8>,
}

/// Owns the notification registration for one mounted desktop application.
#[class(interface)]
pub struct DisplayObserver {
    unsubscribe: Option<Box<dyn FnOnce()>>,
}

#[class]
impl DisplayObserver {
    /// Stop observing accessibility display changes.
    pub fn close(&mut self) {
        if let Some(remove) = self.unsubscribe.take() {
            remove();
        }
    }
}

#[test]
fn display_observer_unsubscribes_once_on_close_or_drop() {
    use std::{cell::Cell, rc::Rc};
    let calls = Rc::new(Cell::new(0));
    for close in [true, false] {
        let count = calls.clone();
        let mut observer = DisplayObserver {
            unsubscribe: Some(Box::new(move || count.set(count.get() + 1))),
        };
        if close {
            observer.close();
            observer.close();
            assert_eq!(calls.get(), 1);
        }
    }
    assert_eq!(calls.get(), 2);
}

impl Drop for DisplayObserver {
    fn drop(&mut self) {
        self.close();
    }
}

/// Host lifecycle, data directory, profile management, and native desktop helpers.
#[module]
pub struct HostBridge;

#[module]
impl HostBridge {
    /// Use solid surfaces when macOS requests reduced transparency or higher contrast.
    pub fn prefers_opaque_surfaces() -> bool {
        #[cfg(target_os = "macos")]
        {
            let workspace = nsh_platform_macos::objc2_app_kit::NSWorkspace::sharedWorkspace();
            workspace.accessibilityDisplayShouldReduceTransparency()
                || workspace.accessibilityDisplayShouldIncreaseContrast()
        }
        #[cfg(not(target_os = "macos"))]
        false
    }

    /// Resolve a monochrome SF Symbol on the user's Mac. NSH images accept
    /// data URLs, so the same view can tint it and fall back to a bundled icon.
    pub fn toolbar_symbol(name: String) -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            use base64::{Engine, engine::general_purpose::STANDARD};
            use nsh_platform_macos::objc2_app_kit::{
                NSBitmapImageFileType, NSBitmapImageRep, NSImage, NSImageSymbolConfiguration,
            };
            use nsh_platform_macos::objc2_foundation::{NSDictionary, NSString};
            let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str(&name),
                None,
            )?;
            // Render the 16pt toolbar icon at Retina resolution before NSH tints it.
            let config = NSImageSymbolConfiguration::configurationWithPointSize_weight(32.0, 0.0);
            let image = image.imageWithSymbolConfiguration(&config)?;
            let bitmap = NSBitmapImageRep::imageRepWithData(image.TIFFRepresentation()?.as_ref())?;
            // SAFETY: PNG accepts an empty property dictionary (default options).
            let png = unsafe {
                bitmap.representationUsingType_properties(
                    NSBitmapImageFileType::PNG,
                    &NSDictionary::new(),
                )
            }?;
            Some(format!(
                "data:image/png;base64,{}",
                STANDARD.encode(png.to_vec())
            ))
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = name;
            None
        }
    }

    /// Notify the UI even when System Settings changes without a focus transition.
    pub fn observe_display_options(on_change: Callback<bool>) -> DisplayObserver {
        #[cfg(target_os = "macos")]
        {
            use nsh_platform_macos::objc2_app_kit::{
                NSWorkspace, NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification,
            };
            use nsh_platform_macos::objc2_foundation::NSNotification;
            let center = NSWorkspace::sharedWorkspace().notificationCenter();
            let block = block2::RcBlock::new(move |_: std::ptr::NonNull<NSNotification>| {
                on_change.post(Self::prefers_opaque_surfaces());
            });
            // SAFETY: AppKit supplies the notification argument. The center copies
            // the block, which owns its callback and only posts to the JS runtime.
            let observer = unsafe {
                center.addObserverForName_object_queue_usingBlock(
                    Some(NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification),
                    None,
                    None,
                    &block,
                )
            };
            DisplayObserver {
                // SAFETY: this is the token returned by this center, removed once.
                unsubscribe: Some(Box::new(move || unsafe {
                    center.removeObserver(observer.as_ref())
                })),
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = on_change;
            DisplayObserver { unsubscribe: None }
        }
    }

    /// Connects to the local host daemon, starting it if needed.
    pub async fn connect() -> Result<ConnectionDto, String> {
        let (info, expected_sha) = background(async {
            let hash_task =
                tokio::task::spawn_blocking(devcroft_client::expected_host_binary_sha256);
            let (_client, info) = connect_client_async().await?;
            let expected_sha = hash_task.await.ok().flatten();
            Ok::<_, String>((info, expected_sha))
        })
        .await
        .map_err(|error| format!("connection worker: {error}"))??;
        let version = info.version.unwrap_or_default();
        if !version.is_compatible() {
            return Err("Please restart Devcroft to update the host protocol".into());
        }
        let host_update_available = match expected_sha.as_deref() {
            Some(expected) if !expected.is_empty() && !info.host_binary_sha256.is_empty() => {
                expected != info.host_binary_sha256
            }
            _ => false,
        };
        let dev_mode = env::var_os("DEVCROFT_DEV")
            .filter(|v| !v.is_empty())
            .is_some()
            || info.data_dir_overridden_by_env;
        let host_log_path = if info.data_dir.is_empty() {
            String::new()
        } else {
            PathBuf::from(&info.data_dir)
                .join("logs")
                .join("host.log")
                .to_string_lossy()
                .into_owned()
        };
        Ok(ConnectionDto {
            host_id: info.host_id,
            channel: version.channel,
            protocol_major: version.protocol_major,
            checkout_strategy: info.checkout_strategy,
            data_dir: info.data_dir,
            data_dir_overridden_by_env: info.data_dir_overridden_by_env,
            host_update_available,
            dev_mode,
            host_log_path,
        })
    }

    /// Reads the host's active, saved, and default data directory state.
    pub async fn get_data_directory() -> Result<DataDirectoryInfoDto, String> {
        let info = call_host_retryable(move |client| async move {
            client
                .host_service()
                .get_data_directory(GetDataDirectoryRequest {})
                .await
        })
        .await?;
        Ok(DataDirectoryInfoDto::from(info))
    }

    /// Saves a custom data directory (or resets to default when empty).
    pub async fn set_data_directory(data_dir: String) -> Result<DataDirectoryInfoDto, String> {
        let info = call_host(move |client| async move {
            client
                .host_service()
                .set_data_directory(SetDataDirectoryRequest { data_dir })
                .await
        })
        .await?;
        invalidate_cached_paths();
        Ok(DataDirectoryInfoDto::from(info))
    }

    /// Stops the running host daemon (used when applying a data directory change).
    pub async fn stop_host() -> Result<bool, String> {
        background(async {
            invalidate_cached_client();
            invalidate_cached_paths();
            let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
            let stopped = devcroft_client::stop_async(&paths)
                .await
                .map_err(|error| format!("{error:#}"))?;
            Ok::<_, String>(stopped.is_some())
        })
        .await
        .map_err(|error| format!("stop worker: {error}"))?
    }

    /// Lists all configured profiles and their provider instances.
    pub async fn list_profiles() -> Result<Vec<ProfileDto>, String> {
        let resp = call_host_retryable(move |client| async move {
            client
                .profile_service()
                .list_profiles(ListProfilesRequest {})
                .await
        })
        .await?;
        Ok(resp.profiles.into_iter().map(ProfileDto::from).collect())
    }

    /// Reads usage for a single provider instance, or the whole profile when the ID is empty.
    pub async fn get_usage_summary(
        input: AppGetUsageSummaryInput,
    ) -> Result<Vec<ProviderUsageEntryDto>, String> {
        let AppGetUsageSummaryInput {
            profile_id,
            refresh_codex,
            provider_instance_id,
        } = input;
        let response = call_host_retryable(move |client| async move {
            client
                .profile_service()
                .get_usage_summary(GetUsageSummaryRequest {
                    profile_id,
                    refresh_codex,
                    provider_instance_id,
                })
                .await
        })
        .await?;
        Ok(response
            .entries
            .into_iter()
            .map(ProviderUsageEntryDto::from)
            .collect())
    }

    /// Creates or updates a profile and its provider instances.
    pub async fn upsert_profile(input: AppUpsertProfileInput) -> Result<ProfileDto, String> {
        let AppUpsertProfileInput {
            profile_id,
            name,
            gh_config_dir,
            git_author_name,
            git_author_email,
            ssh_command,
            instructions_md,
            skills_dir,
            provider_instances,
            use_managed_github_config,
            github_host,
            git_signing_format,
            git_signing_key,
            mcp_servers_json,
            handoff_model,
        } = input;
        let instances: Vec<ProviderInstanceInput> = provider_instances
            .into_iter()
            .map(|inst| ProviderInstanceInput {
                provider_instance_id: inst.provider_instance_id,
                provider: parse_provider_kind(&inst.provider),
                display_name: inst.display_name,
                default_model: inst.default_model,
                default_effort: inst.default_effort,
                config_json: inst.config_json,
            })
            .collect();
        let profile = call_host(move |client| async move {
            client
                .profile_service()
                .upsert_profile(UpsertProfileRequest {
                    profile_id,
                    name,
                    gh_config_dir,
                    git_author_name,
                    git_author_email,
                    ssh_command,
                    instructions_md,
                    skills_dir,
                    provider_instances: instances,
                    use_managed_github_config,
                    github_host,
                    git_signing_format,
                    git_signing_key,
                    mcp_servers_json,
                    handoff_model: Some(handoff_model),
                })
                .await
        })
        .await?;
        Ok(ProfileDto::from(profile))
    }

    /// Returns the active GitHub login for a saved profile.
    pub async fn get_git_hub_account(profile_id: String) -> Result<String, String> {
        call_host_retryable(move |client| async move {
            client
                .profile_service()
                .get_git_hub_account(GetGitHubAccountRequest { profile_id })
                .await
        })
        .await
        .map(|response| response.login)
    }

    /// Deletes a profile (rejected by the host if any workspace still references it).
    pub async fn delete_profile(input: AppDeleteProfileInput) -> Result<bool, String> {
        let AppDeleteProfileInput { profile_id } = input;
        let resp = call_host(move |client| async move {
            client
                .profile_service()
                .delete_profile(DeleteProfileRequest { profile_id })
                .await
        })
        .await?;
        Ok(resp.deleted)
    }

    /// Queries the live models served for a configured provider instance or inline provider account.
    pub async fn list_provider_models(
        input: AppListProviderModelsInput,
    ) -> Result<ProviderModelsResultDto, String> {
        let AppListProviderModelsInput {
            provider_instance_id,
            provider,
            force_refresh,
        } = input;
        let provider_val = parse_provider_kind(&provider);
        let resp = call_host_retryable(move |client| async move {
            client
                .profile_service()
                .list_provider_models(ListProviderModelsRequest {
                    provider_instance_id,
                    provider: provider_val,
                    force_refresh,
                })
                .await
        })
        .await?;
        Ok(ProviderModelsResultDto::from(resp))
    }

    /// Opens a workspace target with a preset app or a user-configured editor.
    pub async fn open_external_editor(input: AppOpenExternalEditorInput) -> Result<bool, String> {
        background(async move {
            let target = tokio::task::spawn_blocking(move || {
                let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
                editor_target(&paths.root, &input.workspace_id, &input.rel_path)
            })
            .await
            .map_err(|e| format!("editor launcher task: {e}"))??;
            launch_editor(input.editor.trim(), &target).await
        })
        .await
        .map_err(|error| format!("editor launcher: {error}"))?
    }

    /// Stage pasted bytes and generate a thumbnail.
    pub async fn save_pasted_image(input: AppSavePastedImageInput) -> Result<DraftFileDto, String> {
        crate::media::convert(move || super::clipboard::save_image(&input.mime, &input.data)).await
    }
    /// Import the clipboard image into the active draft.
    pub async fn paste_clipboard_image() -> Result<Option<DraftFileDto>, String> {
        crate::media::convert(super::clipboard::paste_image).await
    }
    /// Interactively capture a screenshot. Escape cancels the capture.
    pub async fn capture_screenshot() -> Result<Option<DraftFileDto>, String> {
        let path = tokio::task::spawn_blocking(super::clipboard::capture)
            .await
            .map_err(|e| e.to_string())??;
        crate::media::convert(move || path.map(super::clipboard::saved).transpose()).await
    }
    /// Prepare a file from the local picker or drop event.
    pub async fn prepare_draft_file(path: String) -> Result<DraftFileDto, String> {
        crate::media::convert(move || super::clipboard::selected(&path)).await
    }
    /// Read a temporary staged image for the draft preview.
    pub async fn draft_original(path: String) -> Result<String, String> {
        crate::media::convert(move || super::clipboard::original(&path)).await
    }

    /// Detects local Git identity, installed provider CLIs, and existing credential directories for onboarding defaults.
    pub async fn detect_environment() -> Result<EnvironmentInfoDto, String> {
        background(async move {
            tokio::task::spawn_blocking(move || {
                let git_user_name = run_git_config("user.name");
                let git_user_email = run_git_config("user.email");
                let home = env::home_dir();

                let default_codex_home = home
                    .as_ref()
                    .map(|h| h.join(".codex"))
                    .filter(|p| p.is_dir())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let default_claude_dir = home
                    .as_ref()
                    .map(|h| h.join(".claude"))
                    .filter(|p| p.is_dir())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let default_gh_config_dir = home
                    .as_ref()
                    .map(|h| h.join(".config/gh"))
                    .filter(|p| p.is_dir())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();

                Ok::<_, String>(EnvironmentInfoDto {
                    git_user_name,
                    git_user_email,
                    codex_available: binary_exists("codex", home.as_deref()),
                    claude_available: binary_exists("claude", home.as_deref()),
                    antigravity_available: binary_exists("agy", home.as_deref())
                        || binary_exists("antigravity", home.as_deref()),
                    opencode_available: binary_exists("opencode", home.as_deref()),
                    default_codex_home,
                    default_claude_dir,
                    default_gh_config_dir,
                })
            })
            .await
            .map_err(|e| format!("environment detection task: {e}"))?
        })
        .await
        .map_err(|error| format!("environment detection worker: {error}"))?
    }
}

fn editor_target(root: &Path, workspace_id: &str, rel_path: &str) -> Result<PathBuf, String> {
    if !devcroft_protocol::valid_workspace_id(workspace_id) || Path::new(rel_path).is_absolute() {
        return Err("invalid workspace or relative editor path".into());
    }
    let workspaces = root
        .join("workspaces")
        .canonicalize()
        .map_err(|e| format!("resolve workspaces: {e}"))?;
    let workspace = workspaces.join(workspace_id);
    let ws_root = workspace
        .canonicalize()
        .map_err(|e| format!("resolve workspace: {e}"))?;
    if ws_root != workspace {
        return Err("invalid workspace directory".into());
    }
    let candidate = if rel_path.trim().is_empty() {
        ws_root.clone()
    } else {
        ws_root.join(rel_path)
    };
    let target = candidate
        .canonicalize()
        .map_err(|e| format!("resolve editor target: {e}"))?;
    if !target.starts_with(&ws_root) {
        return Err("target path escapes workspace".into());
    }
    Ok(target)
}

#[cfg(target_os = "macos")]
fn editor_app(editor: &Path) -> Option<&Path> {
    match editor.to_str() {
        Some("" | "VS Code") => Some(Path::new("Visual Studio Code")),
        Some("Cursor" | "Zed") => Some(editor),
        _ if editor
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app")) =>
        {
            Some(editor)
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
async fn open_editor_app(app: &Path, target: &Path) -> Result<bool, String> {
    tokio::process::Command::new("/usr/bin/open")
        .arg("-a")
        .arg(app)
        .arg(target)
        .status()
        .await
        .map(|status| status.success())
        .map_err(|e| format!("launch {}: {e}", app.display()))
}

async fn launch_editor(editor: &str, target: &Path) -> Result<bool, String> {
    #[cfg(not(target_os = "macos"))]
    let editor = match editor {
        "Cursor" => "cursor",
        "Zed" => "zed",
        "" | "VS Code" => "code",
        custom => custom,
    };
    let executable = match editor.strip_prefix("~/") {
        Some(rest) => env::home_dir()
            .ok_or("home directory unavailable")?
            .join(rest),
        None => PathBuf::from(editor),
    };
    #[cfg(target_os = "macos")]
    if let Some(app) = editor_app(&executable) {
        return open_editor_app(app, target).await;
    }
    match tokio::process::Command::new(&executable)
        .arg(target)
        .spawn()
    {
        Ok(mut child) => {
            // Foreground editors may run for hours. Reap them independently.
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            Ok(true)
        }
        #[cfg(target_os = "macos")]
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !editor.contains('/') => {
            open_editor_app(&executable, target).await
        }
        Err(e) => Err(format!("launch {editor}: {e}")),
    }
}

#[cfg(test)]
mod editor_tests {
    use super::*;

    #[test]
    fn editor_paths_stay_inside_the_selected_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let ws = root.join("workspaces/demo");
        std::fs::create_dir_all(ws.join("repos")).unwrap();
        std::fs::create_dir(root.join("workspaces/other")).unwrap();
        assert_eq!(
            editor_target(root, "demo", "").unwrap(),
            ws.canonicalize().unwrap()
        );
        assert_eq!(
            editor_target(root, "demo", "repos").unwrap(),
            ws.join("repos").canonicalize().unwrap()
        );
        for id in [
            "",
            "..",
            ".",
            "demo/../other",
            r"demo\other",
            "/tmp",
            "bad\n",
        ] {
            assert!(editor_target(root, id, "").is_err());
        }
        for rel in ["../other", "repos/../../other", "/tmp", "missing"] {
            assert!(editor_target(root, "demo", rel).is_err());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink("../other", ws.join("escape")).unwrap();
            symlink("other", root.join("workspaces/alias")).unwrap();
            symlink("repos", ws.join("inside")).unwrap();
            assert!(editor_target(root, "demo", "escape").is_err());
            assert!(editor_target(root, "alias", "").is_err());
            assert_eq!(
                editor_target(root, "demo", "inside").unwrap(),
                ws.join("repos").canonicalize().unwrap()
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn application_bundles_use_launch_services() {
        let bundle = Path::new("/Applications/My Editor.app");
        assert_eq!(editor_app(bundle), Some(bundle));
        assert_eq!(
            editor_app(Path::new("VS Code")),
            Some(Path::new("Visual Studio Code"))
        );
        assert!(editor_app(Path::new("/usr/local/bin/code")).is_none());
    }
}
