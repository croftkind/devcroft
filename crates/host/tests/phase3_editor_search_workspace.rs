mod support;

use std::{process::Command, sync::Arc};

use devcroft_next_host::{
    checkouts::CheckoutIoLocks,
    content::ContentManager,
    db::{EventBus, HostDb, WorkspaceRegistry},
    profiles::ProfileManager,
    terminal::TerminalManager,
    workspaces::WorkspaceManager,
};
use devcroft_next_protocol::v1::{
    CheckoutSessionReposRequest, CreateEntryRequest, CreateWorkspaceRequest, DeleteEntryRequest,
    FileScope, ListFilesRequest, ProviderInstanceInput, ProviderKind, ReadFileRequest,
    RenameEntryRequest, SearchFilesRequest, UpdateWorkspaceRequest, UpsertProfileRequest,
    WorkspaceFileRef,
};
use tempfile::TempDir;

fn init_bare_repo(root: &std::path::Path, name: &str) -> String {
    let bare = root.join(format!("{name}.git"));
    let work = root.join(format!("{name}-seed"));
    assert!(
        Command::new("git")
            .args(["init", "--bare", bare.to_str().unwrap()])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["clone", bare.to_str().unwrap(), work.to_str().unwrap()])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .current_dir(&work)
            .args(["config", "user.name", "Seed"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .current_dir(&work)
            .args(["config", "user.email", "seed@example.com"])
            .status()
            .unwrap()
            .success()
    );
    std::fs::create_dir_all(work.join("src")).unwrap();
    std::fs::write(
        work.join("src/limiter.rs"),
        "pub fn check_rate_limit(token: &str) -> bool {\n    !token.is_empty()\n}\n",
    )
    .unwrap();
    std::fs::write(work.join("README.md"), "# Demo Repo\nRateLimit docs\n").unwrap();
    assert!(
        Command::new("git")
            .current_dir(&work)
            .args(["add", "-A"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .current_dir(&work)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args(["commit", "-m", "initial"])
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .current_dir(&work)
            .args(["push", "origin", "HEAD"])
            .status()
            .unwrap()
            .success()
    );
    bare.to_string_lossy().into_owned()
}

fn git_local_config(repo_dir: &std::path::Path, key: &str) -> String {
    let out = Command::new("git")
        .current_dir(repo_dir)
        .args(["config", "--local", "--get", key])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[test]
fn phase3_search_files_tree_mutations_and_update_workspace() {
    let temp = TempDir::new().unwrap();
    let repo_url = init_bare_repo(temp.path(), "service");
    let data_dir = temp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();

    let host_db = Arc::new(HostDb::open(&data_dir.join("host.db")).unwrap());
    let registry = Arc::new(WorkspaceRegistry::new(
        data_dir.clone(),
        Arc::clone(&host_db),
    ));
    let events = EventBus::new();
    let checkout_io_locks = Arc::new(CheckoutIoLocks::default());
    let profiles = Arc::new(ProfileManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&events),
    ));
    let terminals = TerminalManager::new(data_dir.clone(), Arc::clone(&registry));
    let workspaces = Arc::new(WorkspaceManager::new(
        Arc::clone(&host_db),
        Arc::clone(&registry),
        Arc::clone(&profiles),
        Arc::clone(&terminals),
        Arc::clone(&events),
        Arc::clone(&checkout_io_locks),
    ));
    let content = ContentManager::new(
        Arc::clone(&registry),
        Arc::clone(&workspaces),
        Arc::clone(&events),
        Arc::clone(&checkout_io_locks),
    );

    let personal = profiles
        .upsert(UpsertProfileRequest {
            command_id: "p1".into(),
            profile_id: String::new(),
            name: "Personal".into(),
            git_author_name: "Personal Dev".into(),
            git_author_email: "personal@example.com".into(),
            ssh_command: String::new(),
            git_signing_format: String::new(),
            git_signing_key: String::new(),
            github_host: String::new(),
            gh_config_dir: String::new(),
            use_managed_github_config: false,
            instructions_md: String::new(),
            skills_dir: String::new(),
            routing_rules_md: String::new(),
            mcp_servers_json: "[]".into(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Scripted as i32,
                display_name: "Scripted".into(),
                default_model: "default".into(),
                default_effort: String::new(),
                config_json: "{}".into(),
                role_bindings: Vec::new(),
            }],
            agent_roles: Vec::new(),
        })
        .unwrap();

    let work = profiles
        .upsert(UpsertProfileRequest {
            command_id: "p2".into(),
            profile_id: String::new(),
            name: "Work".into(),
            git_author_name: "Work Dev".into(),
            git_author_email: "work@corp.example".into(),
            ssh_command: String::new(),
            git_signing_format: String::new(),
            git_signing_key: String::new(),
            github_host: String::new(),
            gh_config_dir: String::new(),
            use_managed_github_config: false,
            instructions_md: String::new(),
            skills_dir: String::new(),
            routing_rules_md: String::new(),
            mcp_servers_json: "[]".into(),
            provider_instances: vec![ProviderInstanceInput {
                provider_instance_id: String::new(),
                provider: ProviderKind::Scripted as i32,
                display_name: "Scripted".into(),
                default_model: "default".into(),
                default_effort: String::new(),
                config_json: "{}".into(),
                role_bindings: Vec::new(),
            }],
            agent_roles: Vec::new(),
        })
        .unwrap();

    let ws = workspaces
        .create(CreateWorkspaceRequest {
            command_id: "ws-1".into(),
            profile_id: personal.profile_id.clone(),
            name: "Alpha".into(),
            clone_urls: vec![repo_url],
            routing_rules_json: "{}".into(),
        })
        .unwrap();
    let ws_id = ws.summary.as_ref().unwrap().workspace_id.clone();
    let repo_id = ws.repos[0].workspace_repo_id.clone();

    let session_id = "editor-session".to_owned();
    let repos = support::seed_idle_session(
        &registry.workspace_dir(&ws_id).unwrap(),
        &ws_id,
        &session_id,
        "Editor session",
    );
    workspaces
        .checkout_session_repos(CheckoutSessionReposRequest {
            command_id: "checkout-editor-session".into(),
            workspace_id: ws_id.clone(),
            session_id: session_id.clone(),
            repos,
        })
        .unwrap();

    // 1. SearchFiles: case-insensitive finds README.md; case-sensitive finds src/limiter.rs.
    let search_ci = content
        .search_files(&SearchFilesRequest {
            workspace_id: ws_id.clone(),
            scope: FileScope::SessionRepo as i32,
            session_id: session_id.clone(),
            workspace_repo_id: String::new(),
            query: "ratelimit".into(),
            case_sensitive: false,
            max_matches: 50,
        })
        .unwrap();
    assert_eq!(search_ci.matches.len(), 1);
    assert_eq!(search_ci.matches[0].rel_path, "README.md");

    let search_cs = content
        .search_files(&SearchFilesRequest {
            workspace_id: ws_id.clone(),
            scope: FileScope::SessionRepo as i32,
            session_id: session_id.clone(),
            workspace_repo_id: String::new(),
            query: "check_rate_limit".into(),
            case_sensitive: true,
            max_matches: 50,
        })
        .unwrap();
    assert_eq!(search_cs.matches.len(), 1);
    assert_eq!(search_cs.matches[0].rel_path, "src/limiter.rs");
    assert_eq!(search_cs.matches[0].line_number, 1);

    // 2. File tree mutations: create folder + file, rename file, read renamed, delete folder.
    content
        .create_entry(CreateEntryRequest {
            command_id: "ce-dir".into(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
                workspace_repo_id: repo_id.clone(),
                rel_path: "src/utils".into(),
            }),
            is_dir: true,
            initial_content: Vec::new(),
        })
        .unwrap();

    // Empty folders are surfaced in ListFiles with is_dir = true.
    let listed = content
        .list_files(&ListFilesRequest {
            workspace_id: ws_id.clone(),
            scope: FileScope::SessionRepo as i32,
            session_id: session_id.clone(),
            workspace_repo_id: repo_id.clone(),
            rel_prefix: String::new(),
            max_entries: 100,
            query: String::new(),
        })
        .unwrap();
    assert!(
        listed
            .entries
            .iter()
            .any(|e| e.rel_path == "src/utils" && e.is_dir)
    );

    // Workspace-root rename cannot cross into managed `repos/` scope.
    content
        .create_entry(CreateEntryRequest {
            command_id: "ce-root-note".into(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::WorkspaceRoot as i32,
                session_id: String::new(),
                workspace_repo_id: String::new(),
                rel_path: "notes.md".into(),
            }),
            is_dir: false,
            initial_content: b"note\n".to_vec(),
        })
        .unwrap();
    let cross_scope_err = content.rename_entry(RenameEntryRequest {
        command_id: "re-cross-scope".into(),
        from_ref: Some(WorkspaceFileRef {
            workspace_id: ws_id.clone(),
            scope: FileScope::WorkspaceRoot as i32,
            session_id: String::new(),
            workspace_repo_id: String::new(),
            rel_path: "notes.md".into(),
        }),
        new_rel_path: "repos/service/notes.md".into(),
    });
    assert!(cross_scope_err.is_err());

    content
        .create_entry(CreateEntryRequest {
            command_id: "ce-file".into(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
                workspace_repo_id: repo_id.clone(),
                rel_path: "src/utils/helper.rs".into(),
            }),
            is_dir: false,
            initial_content: b"pub fn hi() {}\n".to_vec(),
        })
        .unwrap();

    content
        .rename_entry(RenameEntryRequest {
            command_id: "re-file".into(),
            from_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
                workspace_repo_id: repo_id.clone(),
                rel_path: "src/utils/helper.rs".into(),
            }),
            new_rel_path: "src/utils/greet.rs".into(),
        })
        .unwrap();

    let read = content
        .read_file(&ReadFileRequest {
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
                workspace_repo_id: repo_id.clone(),
                rel_path: "src/utils/greet.rs".into(),
            }),
        })
        .unwrap();
    assert_eq!(read.content, b"pub fn hi() {}\n");

    content
        .delete_entry(DeleteEntryRequest {
            command_id: "de-dir".into(),
            file_ref: Some(WorkspaceFileRef {
                workspace_id: ws_id.clone(),
                scope: FileScope::SessionRepo as i32,
                session_id: session_id.clone(),
                workspace_repo_id: repo_id.clone(),
                rel_path: "src/utils".into(),
            }),
            recursive: true,
        })
        .unwrap();

    // Pin the existing task's main conversation and insert queued + failed work requests
    // bound to Personal's provider instance before reassignment.
    let personal_pi = personal.provider_instances[0].provider_instance_id.clone();
    let work_pi = work.provider_instances[0].provider_instance_id.clone();
    let ws_db = registry.open(&ws_id).unwrap();
    ws_db
        .with_tx(|tx| {
            tx.execute(
                "UPDATE conversations SET provider_instance_id = ?1 WHERE conversation_id = ?2",
                rusqlite::params![personal_pi, format!("conv-{session_id}")],
            )?;
            for (req_id, status) in [("wr-queued", "queued"), ("wr-failed", "failed")] {
                tx.execute(
                    "INSERT INTO work_requests (
                         request_id, command_id, conversation_id, source_kind,
                         provider_instance_id, model, effort, options_json,
                         target_repos_json, anchors_json, prompt, wake_depth,
                         status, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?1, ?2, 'user', ?3, 'default', '', '{}', '[]', '[]', 'hi', 0, ?4, 1, 1)",
                    rusqlite::params![req_id, format!("conv-{session_id}"), personal_pi, status],
                )?;
            }
            Ok(())
        })
        .unwrap();

    // 3. UpdateWorkspace: rename, edit routing rules, and reassign profile -> re-syncs local git
    //    config and remaps existing conversation provider bindings to the new profile.
    let updated = workspaces
        .update(UpdateWorkspaceRequest {
            command_id: "upd-ws-1".into(),
            workspace_id: ws_id.clone(),
            name: "Beta Workspace".into(),
            profile_id: work.profile_id.clone(),
            routing_rules_json: r#"{"default_effort":"high"}"#.into(),
        })
        .unwrap();
    assert_eq!(updated.summary.as_ref().unwrap().name, "Beta Workspace");
    assert_eq!(
        updated.summary.as_ref().unwrap().profile_id,
        work.profile_id
    );
    assert_eq!(updated.routing_rules_json, r#"{"default_effort":"high"}"#);

    let remapped_pi: String = ws_db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT provider_instance_id FROM conversations WHERE conversation_id = ?1",
                rusqlite::params![format!("conv-{session_id}")],
                |row| row.get(0),
            )?)
        })
        .unwrap();
    assert_eq!(remapped_pi, work_pi);

    for req_id in ["wr-queued", "wr-failed"] {
        let wr_pi: String = ws_db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT provider_instance_id FROM work_requests WHERE request_id = ?1",
                    rusqlite::params![req_id],
                    |row| row.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(wr_pi, work_pi, "work request {req_id} must remap cleanly");
    }

    let discovery_dir = data_dir
        .join("workspaces")
        .join(&ws_id)
        .join(&ws.repos[0].discovery_rel_path);
    assert_eq!(
        git_local_config(&discovery_dir, "user.email"),
        "work@corp.example"
    );
}
