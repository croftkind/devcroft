use super::*;

#[derive(JsObject)]
pub struct AppGetUsageSummaryInput {
    pub profile_id: String,
    pub refresh_codex: bool,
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
    pub data: String,
}

/// Host lifecycle, data directory, profile management, and native desktop helpers.
#[module]
pub struct HostBridge;

#[module]
impl HostBridge {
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
        let info = call_host(move |client| async move {
            client
                .host_service()
                .get_data_directory(GetDataDirectoryRequest {})
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(data_dir_to_dto(info))
    }

    /// Saves a custom data directory (or resets to default when empty).
    pub async fn set_data_directory(data_dir: String) -> Result<DataDirectoryInfoDto, String> {
        let info = call_host(move |client| async move {
            client
                .host_service()
                .set_data_directory(SetDataDirectoryRequest { data_dir })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        invalidate_cached_paths();
        Ok(data_dir_to_dto(info))
    }

    /// Stops the running host daemon (used when applying a data directory change).
    pub async fn stop_host() -> Result<bool, String> {
        background(async {
            invalidate_cached_client().await;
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
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.profiles.into_iter().map(profile_to_dto).collect())
    }

    /// Reads the latest provider-reported usage for each account in a profile.
    pub async fn get_usage_summary(
        input: AppGetUsageSummaryInput,
    ) -> Result<Vec<ProviderUsageEntryDto>, String> {
        let AppGetUsageSummaryInput {
            profile_id,
            refresh_codex,
        } = input;
        let response = call_host(move |client| async move {
            client
                .profile_service()
                .get_usage_summary(GetUsageSummaryRequest {
                    profile_id,
                    refresh_codex,
                })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(response
            .entries
            .into_iter()
            .map(|entry| ProviderUsageEntryDto {
                provider_instance_id: entry.provider_instance_id,
                status: entry.status,
                summary_json: entry.summary_json,
                updated_at_ms: entry.updated_at_ms,
            })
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
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(profile_to_dto(profile))
    }

    /// Returns the active GitHub login for a saved profile.
    pub async fn get_git_hub_account(profile_id: String) -> Result<String, String> {
        call_host(move |client| async move {
            client
                .profile_service()
                .get_git_hub_account(GetGitHubAccountRequest { profile_id })
                .await
                .map(|response| response.into_inner().login)
                .map_err(|error| error.message().to_owned())
        })
        .await
    }

    /// Deletes a profile (rejected by the host if any workspace still references it).
    pub async fn delete_profile(input: AppDeleteProfileInput) -> Result<bool, String> {
        let AppDeleteProfileInput { profile_id } = input;
        let resp = call_host(move |client| async move {
            client
                .profile_service()
                .delete_profile(DeleteProfileRequest { profile_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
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
        let resp = call_host(move |client| async move {
            client
                .profile_service()
                .list_provider_models(ListProviderModelsRequest {
                    provider_instance_id,
                    provider: provider_val,
                    force_refresh,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(provider_models_to_dto(resp))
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

    /// Saves image bytes from an input paste event and returns the local attachment path.
    pub async fn save_pasted_image(input: AppSavePastedImageInput) -> Result<String, String> {
        let AppSavePastedImageInput { mime, data } = input;
        background(async move {
            tokio::task::spawn_blocking(move || {
                let extension = match mime.as_str() {
                    "image/png" => "png",
                    "image/jpeg" => "jpg",
                    "image/gif" => "gif",
                    "image/webp" => "webp",
                    _ => return Err(format!("Unsupported pasted image format: {mime}")),
                };
                let bytes = STANDARD
                    .decode(data)
                    .map_err(|e| format!("decode image: {e}"))?;
                let dir = std::env::temp_dir().join("devcroft-attachments");
                std::fs::create_dir_all(&dir).map_err(|e| format!("create attachment dir: {e}"))?;
                let path = dir.join(format!("clipboard-{}.{extension}", uuid::Uuid::new_v4()));
                std::fs::write(&path, bytes).map_err(|e| format!("save pasted image: {e}"))?;
                Ok(path.to_string_lossy().into_owned())
            })
            .await
            .map_err(|e| format!("image attachment task: {e}"))?
        })
        .await
        .map_err(|error| format!("image attachment worker: {error}"))?
    }

    /// Reads an image from the OS clipboard, saves it as a PNG under the Devcroft temp attachments
    /// folder, and returns its absolute path (or null if the clipboard has no image).
    pub async fn paste_clipboard_image() -> Result<Option<String>, String> {
        background(async move {
            tokio::task::spawn_blocking(move || {
                let dir = std::env::temp_dir().join("devcroft-attachments");
                std::fs::create_dir_all(&dir)
                    .map_err(|e| format!("create attachment dir: {e}"))?;
                let filename = format!(
                    "clipboard-{}.png",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_millis())
                        .unwrap_or(0)
                );
                let target = dir.join(filename);
                let target_str = target.to_string_lossy().into_owned();

                #[cfg(target_os = "macos")]
                {
                    let script = "on run argv\nset targetPath to (item 1 of argv)\ntry\nset imgData to (the clipboard as «class PNGf»)\nset outFile to open for access (POSIX file targetPath) with write permission\nset eof outFile to 0\nwrite imgData to outFile\nclose access outFile\nreturn targetPath\non error\ntry\nclose access (POSIX file targetPath)\nend try\nreturn \"\"\nend try\nend run";
                    let output = Command::new("osascript")
                        .arg("-e")
                        .arg(script)
                        .arg("--")
                        .arg(&target_str)
                        .output()
                        .map_err(|e| format!("read clipboard image: {e}"))?;
                    if !output.status.success() {
                        return Ok(None);
                    }
                    let saved = String::from_utf8_lossy(&output.stdout).trim().to_owned();
                    if saved.is_empty() || !target.is_file() {
                        return Ok(None);
                    }
                    Ok(Some(saved))
                }

                #[cfg(target_os = "linux")]
                {
                    let prefer_wayland = env::var_os("WAYLAND_DISPLAY").is_some();
                    let candidates: &[(&str, &[&str])] = if prefer_wayland {
                        &[
                            ("wl-paste", &["--no-newline", "--type", "image/png"]),
                            ("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"]),
                        ]
                    } else {
                        &[
                            ("xclip", &["-selection", "clipboard", "-t", "image/png", "-o"]),
                            ("wl-paste", &["--no-newline", "--type", "image/png"]),
                        ]
                    };
                    let mut found_tool = false;
                    for (bin, args) in candidates {
                        match Command::new(bin).args(*args).output() {
                            Ok(output) => {
                                found_tool = true;
                                if output.status.success() && !output.stdout.is_empty() {
                                    std::fs::write(&target, &output.stdout)
                                        .map_err(|e| format!("write clipboard image: {e}"))?;
                                    return Ok(Some(target_str));
                                }
                            }
                            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
                            Err(err) => return Err(format!("read clipboard image via {bin}: {err}")),
                        }
                    }
                    if !found_tool {
                        return Err(
                            "Clipboard image paste on Linux requires 'wl-paste' (Wayland) or 'xclip' (X11)."
                                .to_owned(),
                        );
                    }
                    Ok(None)
                }

                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                {
                    let _ = target_str;
                    Err("Clipboard image paste is not supported on this platform.".to_owned())
                }
            })
            .await
            .map_err(|e| format!("clipboard image task: {e}"))?
        })
        .await
        .map_err(|error| format!("clipboard image worker: {error}"))?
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
