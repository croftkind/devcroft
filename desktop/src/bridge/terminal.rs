use super::*;

#[derive(JsObject)]
pub struct TerminalOpenInput {
    pub scope: String,
    pub workspace_id: String,
    pub session_id: String,
    pub repo_name: String,
    pub cwd: String,
    pub cols: Option<u32>,
    pub rows: Option<u32>,
    pub label: String,
}

#[derive(JsObject)]
pub struct TerminalOpenProviderLoginInput {
    pub profile_id: String,
    pub provider_instance_id: String,
}

#[derive(JsObject)]
pub struct TerminalListInput {
    pub workspace_id: String,
    pub session_id: String,
}

/// Dual-scope persistent PTY sessions (`session_scoped` and `workspace_root`).
#[module]
pub struct TerminalHost;

#[module]
impl TerminalHost {
    /// Opens a persistent host PTY session scoped to a session checkout or workspace root.
    pub async fn open(input: TerminalOpenInput) -> Result<TerminalInfoDto, String> {
        let TerminalOpenInput {
            scope,
            workspace_id,
            session_id,
            repo_name,
            cwd,
            cols,
            rows,
            label,
        } = input;
        let scope_val = parse_terminal_scope(&scope);
        let info = call_host(move |client| async move {
            client
                .terminal_service()
                .open_terminal(OpenTerminalRequest {
                    scope: scope_val,
                    workspace_id,
                    session_id,
                    repo_name,
                    cwd,
                    cols: cols.unwrap_or(100),
                    rows: rows.unwrap_or(28),
                    command: Vec::new(),
                    label,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(terminal_to_dto(info))
    }

    /// Opens the provider sign-in dialog’s PTY using the host-managed account.
    pub async fn open_provider_login(
        input: TerminalOpenProviderLoginInput,
    ) -> Result<TerminalInfoDto, String> {
        let TerminalOpenProviderLoginInput {
            profile_id,
            provider_instance_id,
        } = input;
        let info = call_host(move |client| async move {
            client
                .terminal_service()
                .open_provider_login(OpenProviderLoginRequest {
                    profile_id,
                    provider_instance_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(terminal_to_dto(info))
    }

    /// Opens a GitHub CLI sign-in terminal for the profile's private config.
    pub async fn open_git_hub_login(profile_id: String) -> Result<TerminalInfoDto, String> {
        let info = call_host(move |client| async move {
            client
                .terminal_service()
                .open_git_hub_login(OpenGitHubLoginRequest { profile_id })
                .await
                .map(|response| response.into_inner())
                .map_err(|error| error.message().to_owned())
        })
        .await?;
        Ok(terminal_to_dto(info))
    }

    /// Lists persistent PTY sessions for a workspace or session.
    pub async fn list(input: TerminalListInput) -> Result<Vec<TerminalInfoDto>, String> {
        let TerminalListInput {
            workspace_id,
            session_id,
        } = input;
        let resp = call_host(move |client| async move {
            client
                .terminal_service()
                .list_terminals(ListTerminalsRequest {
                    workspace_id,
                    session_id,
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.terminals.into_iter().map(terminal_to_dto).collect())
    }

    /// Closes a host PTY session by ID.
    pub async fn close(terminal_id: String) -> Result<bool, String> {
        let resp = call_host(move |client| async move {
            client
                .terminal_service()
                .close_terminal(CloseTerminalRequest { terminal_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await?;
        Ok(resp.closed)
    }
}
