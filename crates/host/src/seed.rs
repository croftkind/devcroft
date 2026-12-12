use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use devcroft_next_client::{HostClient, Paths, connect_or_start_async, stop_async};
use devcroft_next_protocol::v1::{
    AddTaskCommentRequest, AgentRole, AgentRoleBinding, AnswerRequestRequest, AttemptStatus,
    CheckoutRepoSpec, CheckoutSessionReposRequest, ConversationKind, CreateConversationRequest,
    CreateSessionRequest, CreateTaskRequest, CreateWorkspaceRequest, DelegateChildRequest,
    EnqueueWorkRequest, FileScope, GetConversationRequest, ListInboxRequest, ListProfilesRequest,
    ListWorkspacesRequest, MarkInboxReadRequest, ProviderInstanceInput, ProviderKind,
    ReadFileRequest, RuntimeRequestStatus, SaveFileRequest, StartReviewRequest,
    UpsertArtifactRequest, UpsertProfileRequest, UpsertWikiEntryRequest, Workspace,
    WorkspaceFileRef,
};
use serde_json::json;
use uuid::Uuid;

pub(crate) mod pull_request;

const SETTLE_TIMEOUT: Duration = Duration::from_secs(15);

pub fn seed_dev_data(reset: bool) -> Result<()> {
    let resolved = Paths::resolve_from_environment()?;
    ensure!(
        resolved.overridden_by_env,
        "refusing to seed without DEVCROFT_NEXT_DATA_DIR set (protects your daily-driver data directory)"
    );
    ensure!(
        resolved.paths.root != resolved.default_dir,
        "refusing to seed the default daily-driver data directory: {}",
        resolved.default_dir.display()
    );
    if let Some(saved) = &resolved.saved_dir {
        ensure!(
            resolved.paths.root != *saved,
            "refusing to seed your saved daily-driver data directory: {}",
            saved.display()
        );
    }

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .context("create seed Tokio runtime")?;
    rt.block_on(seed_async(&resolved.paths, reset))
}

async fn seed_async(paths: &Paths, reset: bool) -> Result<()> {
    if reset {
        let _ = stop_async(paths).await?;
        if paths.root.exists() {
            fs::remove_dir_all(&paths.root)
                .with_context(|| format!("remove dev data directory {}", paths.root.display()))?;
        }
    }

    let (client, _) = connect_or_start_async(paths).await?;
    let remotes_root = paths.root.join("sample-remotes");
    let profiles = client
        .profile_service()
        .list_profiles(ListProfilesRequest {})
        .await
        .context("list existing profiles")?
        .into_inner()
        .profiles;
    if let Some(profile) = profiles.first() {
        let workspaces = client
            .workspace_service()
            .list_workspaces(ListWorkspacesRequest::default())
            .await
            .context("list existing workspaces")?
            .into_inner()
            .workspaces;
        if workspaces.is_empty() {
            let workspace =
                seed_platform_workspace(&client, &remotes_root, &profile.profile_id).await?;
            seed_rollout_task(
                &client,
                &workspace
                    .summary
                    .context("missing platform summary")?
                    .workspace_id,
            )
            .await?;
            println!(
                "Seeded cluster-platform workspace at {}.",
                paths.root.display()
            );
        } else {
            if let Some(platform) = workspaces.iter().find(|ws| ws.name == "cluster-platform") {
                seed_rollout_task(&client, &platform.workspace_id).await?;
                pull_request::seed_dashboard(paths, &platform.workspace_id)?;
            }
            println!(
                "Dev data directory is already seeded at {}.",
                paths.root.display()
            );
        }
        return Ok(());
    }

    let notes_remote = seed_notes_repo(&remotes_root)?;

    // 1. Profiles (Work + Personal) using Scripted dev providers with full mock usage,
    // context, rate limits, models, and effort options.
    let work_profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: cmd_id("seed-profile-work"),
            name: "Work".to_owned(),
            git_author_name: "Ada Lovelace".to_owned(),
            git_author_email: "ada@acme.dev".to_owned(),
            instructions_md: "Keep changes minimal, well-tested, and focused on clarity."
                .to_owned(),
            agent_roles: vec![
                AgentRole {
                    name: "planner".to_owned(),
                    description: "Designs specs, rollout plans, and session breakdowns.".to_owned(),
                },
                AgentRole {
                    name: "implementer".to_owned(),
                    description: "Writes production code and targeted unit tests.".to_owned(),
                },
                AgentRole {
                    name: "reviewer".to_owned(),
                    description: "Audits diffs for correctness, security, and edge cases."
                        .to_owned(),
                },
            ],
            provider_instances: vec![
                ProviderInstanceInput {
                    provider: ProviderKind::Scripted as i32,
                    display_name: "Scripted Pro (Work)".to_owned(),
                    default_model: "scripted-v1".to_owned(),
                    default_effort: "medium".to_owned(),
                    config_json: json!({
                        "autoReply": true,
                        "mockUsage": true,
                        "plan": "Dev Team (Mock)",
                        "fiveHourUsedPercent": 38.5,
                        "sevenDayUsedPercent": 52.0,
                        "contextCapacityTokens": 200_000,
                        "baseContextTokens": 48_200,
                        "estimatedContext": true
                    })
                    .to_string(),
                    role_bindings: vec![AgentRoleBinding {
                        role: "implementer".to_owned(),
                        model: "scripted-v1".to_owned(),
                        effort: "medium".to_owned(),
                    }],
                    ..Default::default()
                },
                ProviderInstanceInput {
                    provider: ProviderKind::Scripted as i32,
                    display_name: "Scripted Fast (Work)".to_owned(),
                    default_model: "scripted-fast".to_owned(),
                    default_effort: "low".to_owned(),
                    config_json: json!({
                        "autoReply": false,
                        "mockUsage": true,
                        "plan": "Dev Pro (Mock)",
                        "fiveHourUsedPercent": 16.0,
                        "sevenDayUsedPercent": 24.5,
                        "contextCapacityTokens": 128_000,
                        "baseContextTokens": 21_600,
                        "estimatedContext": true
                    })
                    .to_string(),
                    role_bindings: vec![AgentRoleBinding {
                        role: "reviewer".to_owned(),
                        model: "scripted-fast".to_owned(),
                        effort: "low".to_owned(),
                    }],
                    ..Default::default()
                },
                ProviderInstanceInput {
                    provider: ProviderKind::Scripted as i32,
                    display_name: "Scripted Deep Think (Work)".to_owned(),
                    default_model: "scripted-reasoning".to_owned(),
                    default_effort: "high".to_owned(),
                    config_json: json!({
                        "autoReply": true,
                        "mockUsage": true,
                        "plan": "Dev Enterprise (Mock)",
                        "fiveHourUsedPercent": 64.0,
                        "sevenDayUsedPercent": 77.5,
                        "contextCapacityTokens": 1_000_000,
                        "baseContextTokens": 184_000,
                        "estimatedContext": false
                    })
                    .to_string(),
                    role_bindings: vec![AgentRoleBinding {
                        role: "planner".to_owned(),
                        model: "scripted-reasoning".to_owned(),
                        effort: "high".to_owned(),
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        })
        .await
        .context("create Work profile")?
        .into_inner();
    let work_pro_id = work_profile
        .provider_instances
        .iter()
        .find(|p| p.display_name == "Scripted Pro (Work)")
        .context("missing Work Pro scripted provider")?
        .provider_instance_id
        .clone();
    let work_fast_id = work_profile
        .provider_instances
        .iter()
        .find(|p| p.display_name == "Scripted Fast (Work)")
        .context("missing Work Fast scripted provider")?
        .provider_instance_id
        .clone();
    let work_think_id = work_profile
        .provider_instances
        .iter()
        .find(|p| p.display_name == "Scripted Deep Think (Work)")
        .context("missing Work Deep Think scripted provider")?
        .provider_instance_id
        .clone();

    let personal_profile = client
        .profile_service()
        .upsert_profile(UpsertProfileRequest {
            command_id: cmd_id("seed-profile-personal"),
            name: "Personal".to_owned(),
            git_author_name: "Ada Personal".to_owned(),
            git_author_email: "ada@personal.dev".to_owned(),
            instructions_md: "Prefer clean Rust and TypeScript idioms with zero bloat.".to_owned(),
            provider_instances: vec![ProviderInstanceInput {
                provider: ProviderKind::Scripted as i32,
                display_name: "Scripted Personal".to_owned(),
                default_model: "scripted-v1".to_owned(),
                default_effort: "medium".to_owned(),
                config_json: json!({
                    "autoReply": true,
                    "mockUsage": true,
                    "plan": "Dev Personal (Mock)",
                    "fiveHourUsedPercent": 27.0,
                    "sevenDayUsedPercent": 41.0,
                    "contextCapacityTokens": 200_000,
                    "baseContextTokens": 31_400,
                    "estimatedContext": true
                })
                .to_string(),
                ..Default::default()
            }],
            ..Default::default()
        })
        .await
        .context("create Personal profile")?
        .into_inner();
    let personal_scripted_id = personal_profile
        .provider_instances
        .iter()
        .find(|p| p.provider == ProviderKind::Scripted as i32)
        .context("missing Personal scripted provider instance")?
        .provider_instance_id
        .clone();

    // 2. Primary Work workspace: `cluster-platform` (api + web + infra).
    let work_ws = seed_platform_workspace(&client, &remotes_root, &work_profile.profile_id).await?;
    let work_ws_id = work_ws
        .summary
        .as_ref()
        .context("missing cluster-platform summary")?
        .workspace_id
        .clone();
    let api_repo_id = work_ws
        .repos
        .iter()
        .find(|r| r.repo_name == "api")
        .context("missing api repo")?
        .workspace_repo_id
        .clone();

    // Workspace Chat: Architecture exploration (uses Scripted Deep Think / 1M context).
    let arch_chat = client.workspace_service().create_session(CreateSessionRequest {
            command_id: cmd_id("seed-session-arch"),
            workspace_id: work_ws_id.clone(),
            title: "Architecture exploration".to_owned(),
            provider_instance_id: work_think_id.clone(),
            model: "scripted-reasoning".to_owned(),
            effort: "high".to_owned(),
            initial_prompt: "How should we structure per-account rate limiting across `api` and `web`?"
                .to_owned(),
            options_json: script_response_with_usage(
                "### Recommended Design\n\n\
                 1. **`api` (`src/limiter.rs`):** Add an in-memory per-account token bucket keyed by `account_id`, returning `Retry-After` headers on `429 Too Many Requests`.\n\
                 2. **`web` (`src/api.ts`):** Respect `Retry-After` and apply jittered exponential backoff for idempotent `GET` requests.\n\
                 3. **`infra` (`deploy/rate-limit.env`):** Keep burst and refill defaults configurable via environment variables.\n\n\
                 ```mermaid\n\
                 flowchart LR\n\
                   Client[Web Client] -->|HTTP Request| Gateway[API Routes]\n\
                   Gateway --> Limiter{Token Bucket}\n\
                   Limiter -->|Allow| Handler[Upstream Handler]\n\
                   Limiter -->|429 + Retry-After| Client\n\
                 ```\n\n\
                 I recommend splitting execution into a primary `api` implementation session with a delegated `web` backoff child thread.",
                &[],
                Some(mock_turn_usage(82_450, 3_180, 61_200, 14_800, 1_940, 0.0842, 184_200, 1_000_000, false)),
            ),
            ..Default::default()
        }).await?.into_inner();
    let arch_chat_id = arch_chat.main_conversation_id;
    wait_conversation_idle(&client, &work_ws_id, "", &arch_chat_id).await?;

    // Artifacts: Markdown rollout plan (2 revisions) + HTML explainer.
    let plan_v1 = client
        .content_service()
        .upsert_artifact(UpsertArtifactRequest {
            command_id: cmd_id("seed-art-plan-v1"),
            workspace_id: work_ws_id.clone(),
            title: "Rate Limiter Rollout Plan".to_owned(),
            mime_type: "text/markdown".to_owned(),
            summary: "Initial rollout phases and token bucket parameters".to_owned(),
            content: b"# Rate Limiter Rollout Plan\n\n\
## Goals\n\
- Protect `api` endpoints against noisy neighbors without throttling healthy accounts.\n\
- Return deterministic `Retry-After` hints so `web` retries gracefully.\n\n\
## Rollout Phases\n\
1. **Shadow mode:** Log would-be `429` rejections without blocking traffic.\n\
2. **Enforce per-account buckets:** 60 req/min sustained, burst of 15.\n\
3. **Client backoff:** Honor `Retry-After` in `web/src/api.ts`.\n"
                .to_vec(),
            created_by_conversation_id: arch_chat_id.clone(),
            expected_rev: 0,
            ..Default::default()
        })
        .await
        .context("create plan artifact rev 1")?
        .into_inner();
    let plan_artifact_id = plan_v1
        .artifact
        .as_ref()
        .context("missing plan artifact")?
        .artifact_id
        .clone();
    client
        .content_service()
        .upsert_artifact(UpsertArtifactRequest {
            command_id: cmd_id("seed-art-plan-v2"),
            workspace_id: work_ws_id.clone(),
            artifact_id: plan_artifact_id.clone(),
            title: "Rate Limiter Rollout Plan".to_owned(),
            mime_type: "text/markdown".to_owned(),
            summary: "Added health-check exemption and observability checklist".to_owned(),
            content: b"# Rate Limiter Rollout Plan\n\n\
## Goals\n\
- Protect `api` endpoints against noisy neighbors without throttling healthy accounts.\n\
- Exempt `/healthz` probes from token consumption.\n\
- Return deterministic `Retry-After` hints so `web` retries gracefully.\n\n\
## Rollout Phases\n\
1. **Shadow mode:** Log would-be `429` rejections without blocking traffic.\n\
2. **Enforce per-account buckets:** 60 req/min sustained, burst of 15, keyed by `X-Account-Id`.\n\
3. **Client backoff:** Honor `Retry-After` in `web/src/api.ts` with capped retries.\n\n\
## Verification\n\
- Unit tests for burst refill and clock monotonicity in `api/src/limiter.rs`.\n\
- Client retry tests for `429` responses in `web/src/api.ts`.\n"
                .to_vec(),
            created_by_conversation_id: arch_chat_id.clone(),
            expected_rev: 1,
        })
        .await
        .context("create plan artifact rev 2")?;

    let html_art = client
        .content_service()
        .upsert_artifact(UpsertArtifactRequest {
            command_id: cmd_id("seed-art-html"),
            workspace_id: work_ws_id.clone(),
            title: "Token Bucket Visual Explainer".to_owned(),
            mime_type: "text/html".to_owned(),
            summary: "Interactive request flow overview for rate limiting".to_owned(),
            content: SAMPLE_HTML_ARTIFACT.as_bytes().to_vec(),
            created_by_conversation_id: arch_chat_id.clone(),
            expected_rev: 0,
            ..Default::default()
        })
        .await
        .context("create HTML artifact")?
        .into_inner();
    let html_artifact_id = html_art
        .artifact
        .as_ref()
        .context("missing HTML artifact")?
        .artifact_id
        .clone();

    // Session 1: Add per-account rate limiting (with main turn, child thread, review thread, and diffs).
    let rate_task = client.task_service().create_task(CreateTaskRequest {
        command_id: cmd_id("seed-task-rate-limit"),
        workspace_id: work_ws_id.clone(),
        title: "Add per-account rate limiting".to_owned(),
        description: "Implement per-account token bucket rate limiting in `api`, add `Retry-After` backoff in `web`, and keep `/healthz` exempt.".to_owned(),
        status: "in_progress".to_owned(),
        artifact_ids: vec![plan_artifact_id, html_artifact_id],
        ..Default::default()
    }).await?.into_inner().summary.context("missing rate limit task")?;
    let rate_session = client
        .workspace_service()
        .create_session(CreateSessionRequest {
            command_id: cmd_id("seed-session-rate-limit"),
            workspace_id: work_ws_id.clone(),
            title: "Add per-account rate limiting".to_owned(),
            task_ids: vec![rate_task.task_id.clone()],
            provider_instance_id: work_think_id.clone(),
            initial_prompt: "Review the linked rate limit task.".to_owned(),
            options_json: script_response_with_usage(
                "Ready to implement the rate limit plan.",
                &[],
                None,
            ),
            ..Default::default()
        })
        .await
        .context("create rate limit session")?
        .into_inner();
    let rate_session_id = rate_session
        .summary
        .as_ref()
        .context("missing rate session summary")?
        .session_id
        .clone();
    wait_conversation_idle(&client, &work_ws_id, "", &rate_session.main_conversation_id).await?;
    client
        .workspace_service()
        .checkout_session_repos(CheckoutSessionReposRequest {
            command_id: cmd_id("seed-checkout-rate-limit"),
            workspace_id: work_ws_id.clone(),
            session_id: rate_session_id.clone(),
            repos: work_ws
                .repos
                .iter()
                .map(|repo| CheckoutRepoSpec {
                    workspace_repo_id: repo.workspace_repo_id.clone(),
                    ..Default::default()
                })
                .collect(),
        })
        .await?
        .into_inner();

    // Main turn modifies `src/limiter.rs` in `api` (uses Scripted Pro / 200k context).
    enqueue_and_wait(
        &client,
        EnqueueWorkRequest {
            command_id: cmd_id("seed-turn-session-main"),
            workspace_id: work_ws_id.clone(),
            conversation_id: rate_session.main_conversation_id.clone(),
            provider_instance_id: work_pro_id.clone(),
            model: "scripted-v1".to_owned(),
            effort: "medium".to_owned(),
            target_repos: vec!["api".to_owned()],
            prompt: "Implement the per-account `TokenBucket` limiter in `api/src/limiter.rs` with retry-after calculation.".to_owned(),
            options_json: script_response_with_usage(
                "Implemented per-account token-bucket accounting in `src/limiter.rs`:\n\n\
                 - Added `LimitDecision::{Allowed, Throttled { retry_after_secs }}`.\n\
                 - Refills tokens proportionally to elapsed seconds, capped at `burst`.\n\
                 - Added unit coverage for burst exhaustion and refill behavior.\n\n\
                 Next up: delegating `web/src/api.ts` backoff handling and wiring `/healthz` exemption in `src/routes.rs`.",
                &[("src/limiter.rs", UPDATED_LIMITER_RS)],
                Some(mock_turn_usage(56_872, 2_140, 44_658, 9_820, 840, 0.0418, 62_400, 200_000, true)),
            ),
            ..Default::default()
        },
    )
    .await?;

    // Delegated child thread modifies `src/api.ts` in `web` (uses Scripted Fast / 128k context).
    let child_resp = client
        .thread_service()
        .delegate_child(DelegateChildRequest {
            command_id: cmd_id("seed-child-web"),
            workspace_id: work_ws_id.clone(),
            session_id: rate_session_id.clone(),
            title: "Update web client backoff".to_owned(),
            prompt: "Respect `429 Too Many Requests` and `Retry-After` headers in `web/src/api.ts`."
                .to_owned(),
            provider_instance_id: work_fast_id.clone(),
            model: "scripted-fast".to_owned(),
            effort: "low".to_owned(),
            target_repos: vec!["web".to_owned()],
            options_json: script_response_with_usage(
                "Updated `src/api.ts` to parse `Retry-After` seconds on `429` responses and retry idempotent requests up to `maxRetries` with jittered backoff.",
                &[("src/api.ts", UPDATED_WEB_API_TS)],
                Some(mock_turn_usage(24_310, 940, 18_200, 4_120, 220, 0.0146, 26_800, 128_000, true)),
            ),
        })
        .await
        .context("delegate web child thread")?
        .into_inner();
    if let Some(child_id) = child_resp
        .conversation
        .as_ref()
        .and_then(|c| c.summary.as_ref())
        .map(|s| s.conversation_id.clone())
    {
        wait_conversation_idle(&client, &work_ws_id, "", &child_id).await?;
    }
    // Wait for any parent wake triggered by child completion to settle cleanly.
    wait_conversation_idle(&client, &work_ws_id, "", &rate_session.main_conversation_id).await?;

    // Review thread over `api` and `web` (uses Scripted Fast).
    let review_resp = client
        .thread_service()
        .start_review(StartReviewRequest {
            command_id: cmd_id("seed-review-rate"),
            workspace_id: work_ws_id.clone(),
            session_id: rate_session_id.clone(),
            prompt: "Review the rate limiter and client backoff diff for edge cases.".to_owned(),
            provider_instance_id: work_fast_id.clone(),
            model: "scripted-fast".to_owned(),
            effort: "medium".to_owned(),
            target_repos: vec!["api".to_owned(), "web".to_owned()],
        })
        .await
        .context("start review thread")?
        .into_inner();
    if let Some(review_id) = review_resp
        .conversation
        .as_ref()
        .and_then(|c| c.summary.as_ref())
        .map(|s| s.conversation_id.clone())
    {
        wait_conversation_idle(&client, &work_ws_id, "", &review_id).await?;
    }

    // Add a clean user edit in `api/src/routes.rs` via SaveFile so Editor & Uncommitted Diff are rich.
    let routes_ref = WorkspaceFileRef {
        workspace_id: work_ws_id.clone(),
        scope: FileScope::SessionRepo as i32,
        session_id: rate_session_id.clone(),
        workspace_repo_id: api_repo_id.clone(),
        rel_path: "src/routes.rs".to_owned(),
    };
    let routes_file = client
        .content_service()
        .read_file(ReadFileRequest {
            file_ref: Some(routes_ref.clone()),
        })
        .await
        .context("read api/src/routes.rs")?
        .into_inner();
    client
        .content_service()
        .save_file(SaveFileRequest {
            command_id: cmd_id("seed-save-routes"),
            file_ref: Some(routes_ref),
            content: UPDATED_ROUTES_RS.as_bytes().to_vec(),
            expected_content_sha256: routes_file.content_sha256,
        })
        .await
        .context("save api/src/routes.rs")?;

    client
        .task_service()
        .create_task(CreateTaskRequest {
            command_id: cmd_id("seed-task-rate-tests"),
            workspace_id: work_ws_id.clone(),
            title: "Cover token bucket refill and exhaustion".to_owned(),
            description: "Verify that a new bucket starts full and replenishes over time."
                .to_owned(),
            status: "done".to_owned(),
            parent_task_id: rate_task.task_id.clone(),
            ..Default::default()
        })
        .await
        .context("seed completed subtask")?;
    client
        .task_service()
        .add_task_comment(AddTaskCommentRequest {
            command_id: cmd_id("seed-task-rate-comment"),
            workspace_id: work_ws_id.clone(),
            task_id: rate_task.task_id.clone(),
            author_kind: "user".to_owned(),
            author_label: "Ada Lovelace".to_owned(),
            body: "The rollout plan and editor changes are ready to review.".to_owned(),
            ..Default::default()
        })
        .await
        .context("seed task comment")?;
    pull_request::seed(
        &client,
        paths,
        &work_ws_id,
        &api_repo_id,
        &rate_session_id,
        &rate_task.task_id,
    )
    .await?;

    pull_request::seed_dashboard(paths, &work_ws_id)?;

    // A pending issue in the same workspace.
    client
        .task_service()
        .create_task(CreateTaskRequest {
            command_id: cmd_id("seed-session-health"),
            workspace_id: work_ws_id.clone(),
            title: "Migrate health checks to structured JSON".to_owned(),
            description: "Return build version, uptime, and dependency readiness from `/healthz` in `api` and update Kubernetes probe expectations in `infra`.".to_owned(),
            ..Default::default()
        })
        .await
        .context("create second work session")?;

    seed_rollout_task(&client, &work_ws_id).await?;

    // 3. Second workspace under Personal: `personal-tools` (`notes-cli`).
    let personal_ws = client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: cmd_id("seed-ws-personal"),
            profile_id: personal_profile.profile_id.clone(),
            name: "personal-tools".to_owned(),
            clone_urls: vec![notes_remote.to_string_lossy().into_owned()],
            routing_rules_json: String::new(),
        })
        .await
        .context("create personal-tools workspace")?
        .into_inner();
    let personal_ws_id = personal_ws
        .summary
        .as_ref()
        .context("missing personal-tools summary")?
        .workspace_id
        .clone();

    let personal_chat = client.workspace_service().create_session(CreateSessionRequest {
            command_id: cmd_id("seed-session-personal-ideas"),
            workspace_id: personal_ws_id.clone(),
            title: "CLI ergonomics ideas".to_owned(),
            provider_instance_id: personal_scripted_id.clone(),
            model: "scripted-v1".to_owned(),
            effort: "medium".to_owned(),
            initial_prompt: "Suggest lightweight ways to filter notes by tags in `notes-cli`.".to_owned(),
            options_json: script_response_with_usage(
                "A small substring + fuzzy tag matcher in `src/cli.rs` keeps startup instant and avoids external dependencies:\n\n\
                 - `notes ls --tag rust` for exact tag filtering.\n\
                 - `notes ls --fuzzy rst` for subsequence matching across tags and titles.",
                &[],
                Some(mock_turn_usage(19_420, 680, 14_100, 3_250, 310, 0.0154, 24_800, 200_000, true)),
            ),
            ..Default::default()
        }).await?.into_inner();
    let personal_chat_id = personal_chat.main_conversation_id;
    wait_conversation_idle(&client, &personal_ws_id, "", &personal_chat_id).await?;

    let personal_session = client
        .workspace_service()
        .create_session(CreateSessionRequest {
            command_id: cmd_id("seed-session-fuzzy"),
            workspace_id: personal_ws_id.clone(),
            title: "Add fuzzy tag filtering".to_owned(),
            provider_instance_id: personal_scripted_id.clone(),
            options_json: script_response_with_usage("I will inspect notes-cli first.", &[], None),
            initial_prompt:
                "Support case-insensitive subsequence matching for `--tag` queries in `notes-cli`."
                    .to_owned(),
            ..Default::default()
        })
        .await
        .context("create personal session")?
        .into_inner();
    wait_conversation_idle(
        &client,
        &personal_ws_id,
        "",
        &personal_session.main_conversation_id,
    )
    .await?;
    client
        .workspace_service()
        .checkout_session_repos(CheckoutSessionReposRequest {
            command_id: cmd_id("seed-checkout-personal"),
            workspace_id: personal_ws_id.clone(),
            session_id: personal_session
                .summary
                .as_ref()
                .context("missing personal session")?
                .session_id
                .clone(),
            repos: vec![CheckoutRepoSpec {
                workspace_repo_id: "notes-cli".to_owned(),
                ..Default::default()
            }],
        })
        .await?;
    enqueue_and_wait(
        &client,
        EnqueueWorkRequest {
            command_id: cmd_id("seed-turn-personal-session"),
            workspace_id: personal_ws_id.clone(),
            conversation_id: personal_session.main_conversation_id.clone(),
            provider_instance_id: personal_scripted_id.clone(),
            model: "scripted-v1".to_owned(),
            effort: "medium".to_owned(),
            target_repos: vec!["notes-cli".to_owned()],
            prompt: "Add fuzzy tag matching to `src/cli.rs`.".to_owned(),
            options_json: script_response_with_usage(
                "Added `fuzzy_matches` helper and integrated it into `filter_notes` in `src/cli.rs`.",
                &[("src/cli.rs", UPDATED_NOTES_CLI_RS)],
                Some(mock_turn_usage(31_840, 1_190, 23_900, 5_640, 520, 0.0268, 36_200, 200_000, true)),
            ),
            ..Default::default()
        },
    )
    .await?;

    // 4. Interlinked Wiki entries (with 2 revisions on `rate-limiting` for history/diff testing).
    client
        .wiki_service()
        .upsert_entry(UpsertWikiEntryRequest {
            command_id: cmd_id("seed-wiki-arch"),
            slug: "architecture-overview".to_owned(),
            source: "---\ntitle: Architecture Overview\ntags: [architecture, platform]\n---\n\n\
                     # Platform Architecture\n\n\
                     The `cluster-platform` workspace spans three repositories:\n\n\
                     - `api`: Rust HTTP service handling auth, routing, and [[rate-limiting]].\n\
                     - `web`: TypeScript frontend consuming `api` with retry backoff.\n\
                     - `infra`: Deployment manifests and environment defaults.\n\n\
                     See [[local-dev-workflow]] for running an isolated dev sandbox.\n"
                .to_owned(),
            expected_content_sha256: String::new(),
        })
        .await
        .context("seed architecture-overview wiki entry")?;

    let rate_wiki_v1 = client
        .wiki_service()
        .upsert_entry(UpsertWikiEntryRequest {
            command_id: cmd_id("seed-wiki-rate-v1"),
            slug: "rate-limiting".to_owned(),
            source: "---\ntitle: Rate Limiting\ntags: [backend, security]\n---\n\n\
                     # Per-Account Rate Limiting\n\n\
                     Part of [[architecture-overview]].\n\n\
                     Each account receives a token bucket (60 requests/min sustained, burst 15).\n"
                .to_owned(),
            expected_content_sha256: String::new(),
        })
        .await
        .context("seed rate-limiting wiki v1")?
        .into_inner();
    let rate_wiki_sha = rate_wiki_v1
        .entry
        .as_ref()
        .context("missing rate-limiting wiki v1 entry")?
        .content_sha256
        .clone();
    client
        .wiki_service()
        .upsert_entry(UpsertWikiEntryRequest {
            command_id: cmd_id("seed-wiki-rate-v2"),
            slug: "rate-limiting".to_owned(),
            source: "---\ntitle: Rate Limiting\ntags: [backend, security]\n---\n\n\
                     # Per-Account Rate Limiting\n\n\
                     Part of [[architecture-overview]].\n\n\
                     Each account receives a token bucket (60 requests/min sustained, burst 15) and\n\
                     throttled responses include an integer `Retry-After` header.\n\n\
                     ## Exemptions\n\
                     - `/healthz` probes bypass token consumption so orchestrators never lose liveness.\n"
                .to_owned(),
            expected_content_sha256: rate_wiki_sha,
        })
        .await
        .context("seed rate-limiting wiki v2")?;

    client
        .wiki_service()
        .upsert_entry(UpsertWikiEntryRequest {
            command_id: cmd_id("seed-wiki-dev"),
            slug: "local-dev-workflow".to_owned(),
            source: "---\ntitle: Local Dev Workflow\ntags: [dev, onboarding]\n---\n\n\
                     # Local Dev Workflow\n\n\
                     Use `mise run dev` to launch an isolated Devcroft Next sandbox backed by `.dev-data/`.\n\
                     Run `mise run seed-dev -- --reset` whenever you want a fresh sample dataset.\n\n\
                     Related: [[architecture-overview]].\n"
                .to_owned(),
            expected_content_sha256: String::new(),
        })
        .await
        .context("seed local-dev-workflow wiki entry")?;

    // 5. General Chats (one under Work, one under Personal).
    let work_general = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            command_id: cmd_id("seed-general-work"),
            profile_id: work_profile.profile_id.clone(),
            kind: ConversationKind::General as i32,
            title: "Daily scratchpad & release checklist".to_owned(),
            provider_instance_id: work_pro_id.clone(),
            ..Default::default()
        })
        .await
        .context("create Work general chat")?
        .into_inner();
    let work_general_id = work_general
        .summary
        .as_ref()
        .context("missing Work general chat summary")?
        .conversation_id
        .clone();
    enqueue_and_wait(
        &client,
        EnqueueWorkRequest {
            command_id: cmd_id("seed-turn-general-work"),
            profile_id: work_profile.profile_id.clone(),
            conversation_id: work_general_id,
            provider_instance_id: work_pro_id,
            model: "scripted-v1".to_owned(),
            effort: "medium".to_owned(),
            prompt: "Summarize today's release readiness checklist.".to_owned(),
            options_json: script_response_with_usage(
                "### Release Checklist\n\n\
                 - [x] Verify `api` token-bucket unit tests pass.\n\
                 - [x] Confirm `/healthz` bypasses rate limiting.\n\
                 - [ ] Smoke-test `web` retry backoff against a throttled staging endpoint.",
                &[],
                Some(mock_turn_usage(
                    18_920, 610, 12_400, 3_810, 290, 0.0149, 22_400, 200_000, true,
                )),
            ),
            ..Default::default()
        },
    )
    .await?;

    let personal_general = client
        .thread_service()
        .create_conversation(CreateConversationRequest {
            command_id: cmd_id("seed-general-personal"),
            profile_id: personal_profile.profile_id.clone(),
            kind: ConversationKind::General as i32,
            title: "Weekend reading & dotfiles notes".to_owned(),
            provider_instance_id: personal_scripted_id.clone(),
            ..Default::default()
        })
        .await
        .context("create Personal general chat")?
        .into_inner();
    let personal_general_id = personal_general
        .summary
        .as_ref()
        .context("missing Personal general chat summary")?
        .conversation_id
        .clone();
    enqueue_and_wait(
        &client,
        EnqueueWorkRequest {
            command_id: cmd_id("seed-turn-general-personal"),
            profile_id: personal_profile.profile_id.clone(),
            conversation_id: personal_general_id,
            provider_instance_id: personal_scripted_id,
            model: "scripted-v1".to_owned(),
            effort: "medium".to_owned(),
            prompt: "Keep a quick list of Neovim + terminal tweaks to try this weekend.".to_owned(),
            options_json: script_response_with_usage(
                "Saved notes for this weekend:\n\n\
                 1. Test Devcroft Next's Neovim navigation preset (`Space` leader + `f` Flash hints).\n\
                 2. Add `~/devcroft-next` to `trusted_config_paths` in `~/.config/mise/config.toml`.",
                &[],
                Some(mock_turn_usage(14_650, 520, 9_800, 2_900, 210, 0.0112, 18_100, 200_000, true)),
            ),
            ..Default::default()
        },
    )
    .await?;

    seed_interaction_examples(&client, &work_ws_id, &work_fast_id).await?;
    seed_sidebar_examples(&client, &work_ws_id, &work_fast_id, &arch_chat_id).await?;

    println!("Seeded dev data at {}.", paths.root.display());
    Ok(())
}

async fn seed_rollout_task(client: &HostClient, workspace_id: &str) -> Result<()> {
    // Stable command receipts let existing dev workspaces pick up the example once.
    let mut tasks = client.task_service();
    let parent = tasks.create_task(CreateTaskRequest {
        command_id: "seed-rollout".into(),
        workspace_id: workspace_id.into(),
        title: "Roll out zero-downtime API deployments".into(),
        status: "in_progress".into(),
        description: r#"Keep **in-flight requests** alive while Kubernetes replaces API pods. Start with a single canary in staging, then promote the same image to production.

## Acceptance Criteria
- [x] Exclude draining pods from service discovery
- [x] Finish active requests before shutdown
- [ ] Verify the staging canary under continuous traffic
- [ ] Publish the production rollback procedure"#.into(),
        ..Default::default()
    }).await?.into_inner().summary.context("missing rollout task")?;

    for (key, title, status, description) in [
        (
            "readiness",
            "Separate readiness from liveness probes",
            "done",
            r#"Keep `/healthz` available during shutdown. The new **readiness** endpoint tells the load balancer when to stop sending traffic.

### Expected responses
- **Serving** — both endpoints return `200 OK`.
- **Draining** — `/readyz` returns `503` while `/healthz` stays green.

### Acceptance Criteria
- [x] Register the new route in `api/src/routes.rs`
- [x] Skip account rate limits for both probes
- [x] Cover both states in route tests"#,
        ),
        (
            "drain",
            "Drain active connections before process exit",
            "done",
            r#"On `SIGTERM`, flip readiness first. Allow **5 seconds** for endpoint propagation and **20 seconds** for active requests to finish.

### Shutdown sequence
1. Mark the pod as draining.
2. Stop accepting connections after the propagation delay.
3. Flush metrics and exit before the 30-second grace period ends.

### Acceptance Criteria
- [x] Complete an in-flight upload during shutdown
- [x] Bound the wait for idle connections
- [x] Record drain duration in `api_shutdown_seconds`"#,
        ),
        (
            "canary",
            "Validate a single staging canary under load",
            "in_progress",
            r#"Send **50 requests per second** through staging while replacing one replica. Compare the canary with the previous image over a ten-minute window.

### Deployment settings
```yaml
strategy:
  type: RollingUpdate
  rollingUpdate:
    maxUnavailable: 0
    maxSurge: 1
```

### Acceptance Criteria
- [x] Capture baseline latency for the current image
- [ ] Confirm zero connection resets during replacement
- [ ] Keep p95 latency within 10% of baseline"#,
        ),
        (
            "runbook",
            "Document promotion and rollback steps",
            "todo",
            r#"Add a release checklist to `infra/runbooks/api.md`. Include the image digest, the previous revision and a link to the staging results.

> Pause promotion if the error rate exceeds 1% for two consecutive minutes.

### Recovery
Restore the previous revision, wait for all replicas to become ready, then replay a sample request through the public gateway.

### Acceptance Criteria
- [ ] Record the last known good revision
- [ ] Rehearse rollback in staging
- [ ] Assign a release owner and a backup"#,
        ),
    ] {
        tasks
            .create_task(CreateTaskRequest {
                command_id: format!("seed-rollout-{key}"),
                workspace_id: workspace_id.into(),
                parent_task_id: parent.task_id.clone(),
                title: title.into(),
                status: status.into(),
                description: description.into(),
                ..Default::default()
            })
            .await
            .context("seed rollout subtask")?;
    }
    Ok(())
}

async fn seed_sidebar_examples(
    client: &HostClient,
    workspace_id: &str,
    provider_instance_id: &str,
    viewed_conversation_id: &str,
) -> Result<()> {
    // Architecture exploration represents a finished result the user already opened.
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let feed = client
            .inbox_service()
            .list_inbox_feed(ListInboxRequest {
                workspace_id: workspace_id.to_owned(),
                ..Default::default()
            })
            .await?
            .into_inner();
        if let Some(item) = feed.items.into_iter().find(|item| {
            item.conversation_id == viewed_conversation_id
                && item.source_kind == "attempt_completion"
        }) {
            client
                .inbox_service()
                .mark_inbox_read(MarkInboxReadRequest {
                    command_id: cmd_id("seed-sidebar-read"),
                    inbox_item_id: item.inbox_item_id,
                    read: true,
                })
                .await?;
            break;
        }
        ensure!(
            Instant::now() < deadline,
            "seeded completion did not reach Agent Activity"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let unread = client
        .workspace_service()
        .create_session(CreateSessionRequest {
            command_id: cmd_id("seed-sidebar-unread"),
            workspace_id: workspace_id.to_owned(),
            title: "Summarize request latency trends".to_owned(),
            provider_instance_id: provider_instance_id.to_owned(),
            initial_prompt: "Summarize the request latency trends from the last preview run."
                .to_owned(),
            options_json: script_response_with_usage(
                "Median latency held steady. The remaining tail spikes line up with cold starts.",
                &[],
                None,
            ),
            ..Default::default()
        })
        .await?
        .into_inner();
    wait_conversation_idle(client, workspace_id, "", &unread.main_conversation_id).await?;

    // Start last so the preview opens on a running session and leaves the other result unread.
    client
        .workspace_service()
        .create_session(CreateSessionRequest {
            command_id: cmd_id("seed-sidebar-running"),
            workspace_id: workspace_id.to_owned(),
            title: "Add Prometheus latency histograms".to_owned(),
            provider_instance_id: provider_instance_id.to_owned(),
            initial_prompt: "Add a latency histogram to the API request middleware.".to_owned(),
            options_json: json!({
                "script_spec": {
                    "chunks": [
                        { "text": "Checking the existing request metrics before choosing histogram buckets…" },
                        { "text": "\n\nI identified the middleware and the buckets to use.", "delay_ms": 900_000 }
                    ]
                }
            }).to_string(),
            ..Default::default()
        })
        .await?;

    Ok(())
}

async fn seed_interaction_examples(
    client: &HostClient,
    workspace_id: &str,
    provider_instance_id: &str,
) -> Result<()> {
    let examples = [
        (
            "Approve a proposed edit",
            json!({
                "chunks": [{ "text": "I have a documentation change ready. Please approve before I continue." }],
                "requests": [{
                    "native_request_id": "demo-approve-edit",
                    "kind": "permission",
                    "title": "Approve the README update?",
                    "options": ["approve", "deny"]
                }],
                "post_request_chunks": [{ "text": "The approval flow is complete." }]
            }),
            true,
        ),
        (
            "Answer an agent question",
            json!({
                "chunks": [{ "text": "Choose how to handle throttled requests." }],
                "requests": [{
                    "native_request_id": "demo-select-retry",
                    "kind": "question",
                    "title": "Which retry strategy should we use?",
                    "options": ["Exponential backoff", "Fixed delay"]
                }],
                "post_request_chunks": [{ "text": "I recorded your choice." }]
            }),
            true,
        ),
        (
            "Retry a failed turn",
            json!({
                "chunks": [{ "text": "Checking the integration tests…" }],
                "fail_message": "Simulated failure while running the integration tests."
            }),
            false,
        ),
    ];
    for (title, options, wait_for_input) in examples {
        let session = client
            .workspace_service()
            .create_session(CreateSessionRequest {
                command_id: cmd_id("seed-interaction"),
                workspace_id: workspace_id.to_owned(),
                title: title.to_owned(),
                provider_instance_id: provider_instance_id.to_owned(),
                initial_prompt: title.to_owned(),
                options_json: json!({ "script_spec": options }).to_string(),
                ..Default::default()
            })
            .await
            .with_context(|| format!("seed session {title}"))?
            .into_inner();
        let conversation_id = session.main_conversation_id;
        if !wait_for_input {
            wait_conversation_idle(client, workspace_id, "", &conversation_id).await?;
            continue;
        }
        let deadline = Instant::now() + SETTLE_TIMEOUT;
        loop {
            let snapshot = client
                .thread_service()
                .get_conversation(GetConversationRequest {
                    workspace_id: workspace_id.to_owned(),
                    conversation_id: conversation_id.clone(),
                    ..Default::default()
                })
                .await?
                .into_inner();
            if snapshot
                .pending_requests
                .iter()
                .any(|request| request.status == RuntimeRequestStatus::Pending as i32)
            {
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "seeded session {title} never paused for input"
            );
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
    Ok(())
}

async fn seed_platform_workspace(
    client: &HostClient,
    remotes_root: &Path,
    profile_id: &str,
) -> Result<Workspace> {
    let remotes = [
        seed_api_repo(remotes_root)?,
        seed_web_repo(remotes_root)?,
        seed_infra_repo(remotes_root)?,
    ];
    Ok(client
        .workspace_service()
        .create_workspace(CreateWorkspaceRequest {
            command_id: cmd_id("seed-ws-platform"),
            profile_id: profile_id.to_owned(),
            name: "cluster-platform".to_owned(),
            clone_urls: remotes
                .iter()
                .map(|path| path.to_string_lossy().into_owned())
                .collect(),
            routing_rules_json: String::new(),
        })
        .await
        .context("create cluster-platform workspace")?
        .into_inner())
}

fn cmd_id(prefix: &str) -> String {
    format!("{prefix}-{}", Uuid::new_v4())
}

#[allow(clippy::too_many_arguments)]
fn mock_turn_usage(
    input_tokens: u64,
    output_tokens: u64,
    cached_read_tokens: u64,
    cached_write_tokens: u64,
    thinking_tokens: u64,
    cost_usd: f64,
    context_used_tokens: u64,
    context_capacity_tokens: u64,
    estimated: bool,
) -> serde_json::Value {
    json!({
        "turn": {
            "inputTokens": input_tokens,
            "outputTokens": output_tokens,
            "cachedReadTokens": cached_read_tokens,
            "cachedWriteTokens": cached_write_tokens,
            "thinkingTokens": thinking_tokens,
            "totalTokens": input_tokens + output_tokens,
            "costUsd": cost_usd
        },
        "context": {
            "usedTokens": context_used_tokens,
            "capacityTokens": context_capacity_tokens,
            "estimated": estimated
        }
    })
}

fn script_response_with_usage(
    text: &str,
    write_files: &[(&str, &str)],
    usage: Option<serde_json::Value>,
) -> String {
    let files: Vec<_> = write_files
        .iter()
        .map(|(rel_path, content)| json!({ "rel_path": rel_path, "content": content }))
        .collect();
    let mut spec = json!({
        "ack_delay_ms": 0,
        "chunks": [{ "text": text, "delay_ms": 0 }],
        "write_files": files,
    });
    if let Some(usage) = usage {
        spec["usage"] = usage;
    }
    json!({ "script_spec": spec }).to_string()
}

async fn enqueue_and_wait(client: &HostClient, req: EnqueueWorkRequest) -> Result<()> {
    let workspace_id = req.workspace_id.clone();
    let profile_id = req.profile_id.clone();
    let conversation_id = req.conversation_id.clone();
    client
        .thread_service()
        .enqueue_work(req)
        .await
        .with_context(|| format!("enqueue seeded work for {conversation_id}"))?;
    wait_conversation_idle(client, &workspace_id, &profile_id, &conversation_id).await
}

async fn wait_conversation_idle(
    client: &HostClient,
    workspace_id: &str,
    profile_id: &str,
    conversation_id: &str,
) -> Result<()> {
    let deadline = Instant::now() + SETTLE_TIMEOUT;
    loop {
        let snap = client
            .thread_service()
            .get_conversation(GetConversationRequest {
                workspace_id: workspace_id.to_owned(),
                profile_id: profile_id.to_owned(),
                conversation_id: conversation_id.to_owned(),
                ..Default::default()
            })
            .await
            .with_context(|| format!("poll seeded conversation {conversation_id}"))?
            .into_inner();
        for pending in snap
            .pending_requests
            .iter()
            .filter(|req| req.status == RuntimeRequestStatus::Pending as i32)
        {
            let _ = client
                .thread_service()
                .answer_request(AnswerRequestRequest {
                    command_id: format!("seed-answer-{}", pending.runtime_request_id),
                    workspace_id: workspace_id.to_owned(),
                    profile_id: profile_id.to_owned(),
                    runtime_request_id: pending.runtime_request_id.clone(),
                    decision: "allow".to_owned(),
                    answer_json: "{}".to_owned(),
                })
                .await;
        }
        let active_status = snap
            .summary
            .as_ref()
            .map(|s| s.active_attempt_status)
            .unwrap_or(AttemptStatus::Unspecified as i32);
        let queued = snap
            .summary
            .as_ref()
            .map(|s| s.queued_count)
            .unwrap_or_default();
        let busy = matches!(
            AttemptStatus::try_from(active_status).unwrap_or(AttemptStatus::Unspecified),
            AttemptStatus::Dispatching
                | AttemptStatus::Running
                | AttemptStatus::WaitingForInput
                | AttemptStatus::Cancelling
        );
        if !busy && queued == 0 {
            return Ok(());
        }
        if Instant::now() >= deadline {
            bail!("seeded conversation {conversation_id} did not settle within {SETTLE_TIMEOUT:?}");
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn init_sample_repo(root: &Path, name: &str, files: &[(&str, &str)]) -> Result<PathBuf> {
    let repo = root.join(name);
    if repo.join(".git").is_dir() && run_git(&repo, &["rev-parse", "--verify", "HEAD"]).is_ok() {
        return Ok(repo);
    }
    fs::create_dir_all(&repo)?;
    run_git(&repo, &["init", "-q", "-b", "main", "--template="])?;
    for (rel, content) in files {
        let dest = repo.join(rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dest, content)?;
    }
    run_git(&repo, &["add", "."])?;
    run_git(
        &repo,
        &[
            "-c",
            "user.name=Devcroft Seed",
            "-c",
            "user.email=seed@devcroft.local",
            "commit",
            "-qm",
            "Initial seed commit",
        ],
    )?;
    Ok(repo)
}

fn run_git(repo: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .current_dir(repo)
        .args(args)
        .output()
        .with_context(|| format!("run git {:?} in {}", args, repo.display()))?;
    ensure!(
        output.status.success(),
        "git {:?} failed in {}: {}",
        args,
        repo.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    );
    String::from_utf8(output.stdout).context("seed git output is not UTF-8")
}

fn seed_api_repo(remotes_root: &Path) -> Result<PathBuf> {
    init_sample_repo(
        remotes_root,
        "api",
        &[
            (
                "README.md",
                "# Cluster Platform API\n\nHTTP API service for account routing and rate limiting.\n",
            ),
            (
                "Cargo.toml",
                "[package]\nname = \"cluster-api\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            (
                "src/main.rs",
                "mod limiter;\nmod routes;\n\nfn main() {\n    println!(\"cluster-api listening on :8080\");\n}\n",
            ),
            (
                "src/limiter.rs",
                "use std::collections::HashMap;\n\n\
                 pub struct TokenBucket {\n\
                 \x20   pub burst: u32,\n\
                 \x20   pub refill_per_sec: f64,\n\
                 \x20   buckets: HashMap<String, f64>,\n\
                 }\n\n\
                 impl TokenBucket {\n\
                 \x20   pub fn new(burst: u32, refill_per_sec: f64) -> Self {\n\
                 \x20       Self { burst, refill_per_sec, buckets: HashMap::new() }\n\
                 \x20   }\n\n\
                 \x20   pub fn allow(&mut self, account_id: &str) -> bool {\n\
                 \x20       let tokens = self.buckets.entry(account_id.to_owned()).or_insert(self.burst as f64);\n\
                 \x20       if *tokens >= 1.0 {\n\
                 \x20           *tokens -= 1.0;\n\
                 \x20           true\n\
                 \x20       } else {\n\
                 \x20           false\n\
                 \x20       }\n\
                 \x20   }\n\
                 }\n",
            ),
            (
                "src/routes.rs",
                "pub fn is_exempt_from_rate_limit(path: &str) -> bool {\n\
                 \x20   path == \"/metrics\"\n\
                 }\n",
            ),
        ],
    )
}

fn seed_web_repo(remotes_root: &Path) -> Result<PathBuf> {
    init_sample_repo(
        remotes_root,
        "web",
        &[
            (
                "README.md",
                "# Cluster Platform Web\n\nTypeScript client for the cluster platform.\n",
            ),
            (
                "package.json",
                "{\n  \"name\": \"cluster-web\",\n  \"version\": \"0.1.0\",\n  \"private\": true\n}\n",
            ),
            (
                "src/App.tsx",
                "export function App() {\n  return \"Cluster Platform Dashboard\";\n}\n",
            ),
            (
                "src/api.ts",
                "export async function apiFetch(url: string, init?: RequestInit): Promise<Response> {\n\
                 \x20 return fetch(url, init);\n\
                 }\n",
            ),
        ],
    )
}

fn seed_infra_repo(remotes_root: &Path) -> Result<PathBuf> {
    init_sample_repo(
        remotes_root,
        "infra",
        &[
            (
                "README.md",
                "# Cluster Platform Infra\n\nKubernetes manifests and runtime defaults.\n",
            ),
            (
                "deploy/api.yaml",
                "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: cluster-api\nspec:\n  replicas: 2\n",
            ),
            (
                "deploy/rate-limit.env",
                "RATE_LIMIT_BURST=15\nRATE_LIMIT_REFILL_PER_SEC=1.0\n",
            ),
        ],
    )
}

fn seed_notes_repo(remotes_root: &Path) -> Result<PathBuf> {
    init_sample_repo(
        remotes_root,
        "notes-cli",
        &[
            (
                "README.md",
                "# notes-cli\n\nFast terminal note browser and tag filter.\n",
            ),
            (
                "Cargo.toml",
                "[package]\nname = \"notes-cli\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
            (
                "src/cli.rs",
                "pub fn filter_notes<'a>(notes: &'a [(&str, &str)], tag: &str) -> Vec<&'a str> {\n\
                 \x20   notes.iter().filter(|(_, t)| *t == tag).map(|(title, _)| *title).collect()\n\
                 }\n",
            ),
        ],
    )
}

const UPDATED_LIMITER_RS: &str = r#"use std::{collections::HashMap, time::Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitDecision {
    Allowed,
    Throttled { retry_after_secs: u64 },
}

struct BucketState {
    tokens: f64,
    last_refill: Instant,
}

pub struct TokenBucket {
    pub burst: u32,
    pub refill_per_sec: f64,
    buckets: HashMap<String, BucketState>,
}

impl TokenBucket {
    pub fn new(burst: u32, refill_per_sec: f64) -> Self {
        Self {
            burst,
            refill_per_sec,
            buckets: HashMap::new(),
        }
    }

    pub fn check(&mut self, account_id: &str, now: Instant) -> LimitDecision {
        let state = self
            .buckets
            .entry(account_id.to_owned())
            .or_insert_with(|| BucketState {
                tokens: self.burst as f64,
                last_refill: now,
            });
        let elapsed = now.saturating_duration_since(state.last_refill).as_secs_f64();
        state.tokens = (state.tokens + elapsed * self.refill_per_sec).min(self.burst as f64);
        state.last_refill = now;

        if state.tokens >= 1.0 {
            state.tokens -= 1.0;
            LimitDecision::Allowed
        } else {
            let deficit = 1.0 - state.tokens;
            let retry_after_secs = (deficit / self.refill_per_sec.max(0.01)).ceil() as u64;
            LimitDecision::Throttled {
                retry_after_secs: retry_after_secs.max(1),
            }
        }
    }
}
"#;

const UPDATED_ROUTES_RS: &str = r#"pub fn is_exempt_from_rate_limit(path: &str) -> bool {
    matches!(path, "/healthz" | "/readyz" | "/metrics")
}
"#;

const UPDATED_WEB_API_TS: &str = r#"export interface ApiFetchOptions extends RequestInit {
  maxRetries?: number;
}

export async function apiFetch(url: string, options: ApiFetchOptions = {}): Promise<Response> {
  const { maxRetries = 2, ...init } = options;
  const method = (init.method ?? "GET").toUpperCase();
  const idempotent = method === "GET" || method === "HEAD";

  for (let attempt = 0; ; attempt += 1) {
    const response = await fetch(url, init);
    if (response.status !== 429 || !idempotent || attempt >= maxRetries) {
      return response;
    }
    const header = Number.parseInt(response.headers.get("Retry-After") ?? "1", 10);
    const delayMs = Math.max(1, Number.isFinite(header) ? header : 1) * 1000;
    await new Promise((resolve) => setTimeout(resolve, delayMs));
  }
}
"#;

const UPDATED_NOTES_CLI_RS: &str = r#"pub fn fuzzy_matches(haystack: &str, needle: &str) -> bool {
    let mut chars = needle.chars().flat_map(char::to_lowercase);
    let Some(mut target) = chars.next() else {
        return true;
    };
    for ch in haystack.chars().flat_map(char::to_lowercase) {
        if ch == target {
            match chars.next() {
                Some(next) => target = next,
                None => return true,
            }
        }
    }
    false
}

pub fn filter_notes<'a>(notes: &'a [(&str, &str)], tag: &str) -> Vec<&'a str> {
    notes
        .iter()
        .filter(|(_, t)| fuzzy_matches(t, tag))
        .map(|(title, _)| *title)
        .collect()
}
"#;

const SAMPLE_HTML_ARTIFACT: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <title>Token Bucket Visual Explainer</title>
  <style>
    body { margin: 0; padding: 24px; background: #0f1117; color: #e6e8ef; font-family: -apple-system, BlinkMacSystemFont, sans-serif; }
    .card { max-width: 680px; margin: 0 auto; background: #161923; border: 1px solid #282d3e; border-radius: 14px; padding: 20px; }
    h1 { margin: 0 0 8px; font-size: 18px; }
    p { margin: 0 0 16px; color: #9aa3b8; font-size: 13px; line-height: 1.5; }
    .flow { display: grid; grid-template-columns: repeat(3, 1fr); gap: 12px; margin-bottom: 16px; }
    .node { background: #1d2230; border: 1px solid #30374c; border-radius: 10px; padding: 12px; }
    .node strong { display: block; font-size: 13px; margin-bottom: 4px; color: #8ab4fb; }
    .node span { font-size: 12px; color: #b8c0d4; }
    .pill { display: inline-block; padding: 3px 8px; border-radius: 999px; font-size: 11px; background: #1a2e25; color: #6cd09d; border: 1px solid #2a5340; }
  </style>
</head>
<body>
  <div class="card">
    <span class="pill">Rate Limiter Architecture</span>
    <h1>Per-Account Token Bucket Flow</h1>
    <p>Each account gets an isolated bucket (burst 15, refill 1 req/sec). Exempt probes like <code>/healthz</code> bypass token accounting.</p>
    <div class="flow">
      <div class="node"><strong>1. Web Client</strong><span>Sends request with account header; retries idempotent 429 using Retry-After.</span></div>
      <div class="node"><strong>2. API Limiter</strong><span>Refills tokens monotonically and deducts 1 token per non-exempt request.</span></div>
      <div class="node"><strong>3. Decision</strong><span>Allows request or returns 429 with integer Retry-After seconds.</span></div>
    </div>
  </div>
</body>
</html>
"#;
