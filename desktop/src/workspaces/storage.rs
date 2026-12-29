use crate::bridge::{call_host, call_host_retryable};
use devcroft_protocol::v1::{
    BulkCleanupAction, BulkCleanupWorkspaceRequest, BulkCleanupWorkspaceResponse,
    InspectWorkspaceStorageRequest, SessionStorageEntry, UpdateWorkspaceCleanupPolicyRequest,
    WorkspaceCleanupPolicy, WorkspaceStorageReport,
};
use nsh_core::prelude::*;

#[derive(JsObject)]
pub struct WorkspaceCleanupPolicyDto {
    pub auto_archive_merged_prs: bool,
    pub merged_pr_grace_hours: i32,
    pub auto_archive_idle_enabled: bool,
    pub idle_days: i32,
    pub prune_stale_pr_checkouts_enabled: bool,
    pub pr_checkout_idle_days: i32,
    pub updated_at_ms: i64,
}

#[derive(JsObject)]
pub struct SessionStorageEntryDto {
    pub session_id: String,
    pub title: String,
    pub cleanup_phase: String,
    pub checkout_bytes: i64,
    pub build_artifact_bytes: i64,
    pub checkout_repo_count: i32,
    pub uncommitted_file_count: i32,
    pub local_only_commit_count: i32,
    pub has_active_attempts: bool,
    pub has_open_terminals: bool,
    pub pr_status: String,
    pub last_activity_ms: i64,
    pub safe_to_archive: bool,
    pub build_artifact_dirs: Vec<String>,
}

#[derive(JsObject)]
pub struct WorkspaceStorageReportDto {
    pub workspace_id: String,
    pub total_session_bytes: i64,
    pub total_build_artifact_bytes: i64,
    pub pr_checkouts_bytes: i64,
    pub discovery_repos_bytes: i64,
    pub pr_checkout_count: i32,
    pub orphaned_session_dir_count: i32,
    pub sessions: Vec<SessionStorageEntryDto>,
    pub policy: WorkspaceCleanupPolicyDto,
}

#[derive(JsObject)]
pub struct BulkCleanupWorkspaceResultDto {
    pub archived_session_count: i32,
    pub cleaned_build_dir_count: i32,
    pub pruned_pr_checkout_count: i32,
    pub skipped_session_count: i32,
    pub reclaimed_bytes: i64,
    pub archived_session_ids: Vec<String>,
    pub skipped_reasons: Vec<String>,
}

impl From<WorkspaceCleanupPolicy> for WorkspaceCleanupPolicyDto {
    fn from(policy: WorkspaceCleanupPolicy) -> Self {
        Self {
            auto_archive_merged_prs: policy.auto_archive_merged_prs,
            merged_pr_grace_hours: policy.merged_pr_grace_hours,
            auto_archive_idle_enabled: policy.auto_archive_idle_enabled,
            idle_days: policy.idle_days,
            prune_stale_pr_checkouts_enabled: policy.prune_stale_pr_checkouts_enabled,
            pr_checkout_idle_days: policy.pr_checkout_idle_days,
            updated_at_ms: policy.updated_at_ms,
        }
    }
}

impl From<SessionStorageEntry> for SessionStorageEntryDto {
    fn from(entry: SessionStorageEntry) -> Self {
        Self {
            session_id: entry.session_id,
            title: entry.title,
            cleanup_phase: entry.cleanup_phase,
            checkout_bytes: entry.checkout_bytes,
            build_artifact_bytes: entry.build_artifact_bytes,
            checkout_repo_count: entry.checkout_repo_count,
            uncommitted_file_count: entry.uncommitted_file_count,
            local_only_commit_count: entry.local_only_commit_count,
            has_active_attempts: entry.has_active_attempts,
            has_open_terminals: entry.has_open_terminals,
            pr_status: entry.pr_status,
            last_activity_ms: entry.last_activity_ms,
            safe_to_archive: entry.safe_to_archive,
            build_artifact_dirs: entry.build_artifact_dirs,
        }
    }
}

impl From<WorkspaceStorageReport> for WorkspaceStorageReportDto {
    fn from(report: WorkspaceStorageReport) -> Self {
        Self {
            workspace_id: report.workspace_id,
            total_session_bytes: report.total_session_bytes,
            total_build_artifact_bytes: report.total_build_artifact_bytes,
            pr_checkouts_bytes: report.pr_checkouts_bytes,
            discovery_repos_bytes: report.discovery_repos_bytes,
            pr_checkout_count: report.pr_checkout_count,
            orphaned_session_dir_count: report.orphaned_session_dir_count,
            sessions: report
                .sessions
                .into_iter()
                .map(SessionStorageEntryDto::from)
                .collect(),
            policy: WorkspaceCleanupPolicyDto::from(report.policy.unwrap_or(
                WorkspaceCleanupPolicy {
                    auto_archive_merged_prs: false,
                    merged_pr_grace_hours: 24,
                    auto_archive_idle_enabled: false,
                    idle_days: 14,
                    prune_stale_pr_checkouts_enabled: true,
                    pr_checkout_idle_days: 14,
                    updated_at_ms: 0,
                },
            )),
        }
    }
}

impl From<BulkCleanupWorkspaceResponse> for BulkCleanupWorkspaceResultDto {
    fn from(resp: BulkCleanupWorkspaceResponse) -> Self {
        Self {
            archived_session_count: resp.archived_session_count,
            cleaned_build_dir_count: resp.cleaned_build_dir_count,
            pruned_pr_checkout_count: resp.pruned_pr_checkout_count,
            skipped_session_count: resp.skipped_session_count,
            reclaimed_bytes: resp.reclaimed_bytes,
            archived_session_ids: resp.archived_session_ids,
            skipped_reasons: resp.skipped_reasons,
        }
    }
}

fn parse_bulk_cleanup_action(action: &str) -> i32 {
    match action {
        "archive_clean_sessions" => BulkCleanupAction::ArchiveCleanSessions as i32,
        "archive_merged_pr_sessions" => BulkCleanupAction::ArchiveMergedPrSessions as i32,
        "archive_idle_sessions" => BulkCleanupAction::ArchiveIdleSessions as i32,
        "clean_build_artifacts" => BulkCleanupAction::CleanBuildArtifacts as i32,
        "prune_pr_checkouts" => BulkCleanupAction::PrunePrCheckouts as i32,
        "run_retention_sweep" => BulkCleanupAction::RunRetentionSweep as i32,
        _ => BulkCleanupAction::Unspecified as i32,
    }
}

#[derive(JsObject)]
pub struct WorkspaceUpdateCleanupPolicyInput {
    pub workspace_id: String,
    pub auto_archive_merged_prs: bool,
    pub merged_pr_grace_hours: i32,
    pub auto_archive_idle_enabled: bool,
    pub idle_days: i32,
    pub prune_stale_pr_checkouts_enabled: bool,
    pub pr_checkout_idle_days: i32,
}

#[derive(JsObject)]
pub struct WorkspaceBulkCleanupInput {
    pub workspace_id: String,
    pub action: String,
    pub session_ids: Vec<String>,
    pub idle_days: i32,
}

pub(super) async fn inspect_workspace_storage(
    workspace_id: String,
) -> Result<WorkspaceStorageReportDto, String> {
    let resp = call_host_retryable(move |client| async move {
        client
            .workspace_service()
            .inspect_workspace_storage(InspectWorkspaceStorageRequest { workspace_id })
            .await
    })
    .await?;
    Ok(WorkspaceStorageReportDto::from(resp))
}

pub(super) async fn update_workspace_cleanup_policy(
    input: WorkspaceUpdateCleanupPolicyInput,
) -> Result<WorkspaceCleanupPolicyDto, String> {
    let WorkspaceUpdateCleanupPolicyInput {
        workspace_id,
        auto_archive_merged_prs,
        merged_pr_grace_hours,
        auto_archive_idle_enabled,
        idle_days,
        prune_stale_pr_checkouts_enabled,
        pr_checkout_idle_days,
    } = input;
    let resp = call_host(move |client| async move {
        client
            .workspace_service()
            .update_workspace_cleanup_policy(UpdateWorkspaceCleanupPolicyRequest {
                workspace_id,
                policy: Some(WorkspaceCleanupPolicy {
                    auto_archive_merged_prs,
                    merged_pr_grace_hours,
                    auto_archive_idle_enabled,
                    idle_days,
                    prune_stale_pr_checkouts_enabled,
                    pr_checkout_idle_days,
                    updated_at_ms: 0,
                }),
            })
            .await
    })
    .await?;
    Ok(WorkspaceCleanupPolicyDto::from(resp))
}

pub(super) async fn bulk_cleanup_workspace(
    input: WorkspaceBulkCleanupInput,
) -> Result<BulkCleanupWorkspaceResultDto, String> {
    let WorkspaceBulkCleanupInput {
        workspace_id,
        action,
        session_ids,
        idle_days,
    } = input;
    let action_code = parse_bulk_cleanup_action(&action);
    let resp = call_host(move |client| async move {
        client
            .workspace_service()
            .bulk_cleanup_workspace(BulkCleanupWorkspaceRequest {
                workspace_id,
                action: action_code,
                session_ids,
                idle_days,
            })
            .await
    })
    .await?;
    Ok(BulkCleanupWorkspaceResultDto::from(resp))
}
