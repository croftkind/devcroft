#[cfg(target_os = "macos")]
mod artifact_webview;
mod bridge;
mod mermaid;
mod terminal;
mod wiki;
mod workspaces;

use nsh_core::prelude::*;

pub use bridge::{
    AgentRoleBindingDto, AgentRoleDto, ArtifactBodyDto, ArtifactPreviewAssetDto,
    ArtifactPublicationDto, ArtifactRevisionDto, ArtifactSummaryDto, AttemptDto,
    CancelAttemptResultDto, ConnectionDto, ContentHost, ConversationSnapshotDto,
    ConversationSummaryDto, DataDirectoryInfoDto, DelegationDto, EnqueueWorkResultDto,
    EnvironmentInfoDto, EventEnvelopeDto, EventSubscription, FileEntryDto, HostBridge,
    ListFilesResultDto, ProfileDto, ProviderInstanceDto, ProviderInstanceInputDto,
    ReadFileResultDto, ResolveUncertainResultDto, RetryAttemptResultDto, RuntimeRequestDto,
    SaveFileResultDto, TerminalHost, TerminalInfoDto, ThreadHost, TimelineItemDto, WorkRequestDto,
};
pub use bridge::{
    AgentSessionDto, AgentSessionsDto, InboxCursorDto, InboxHost, InboxItemDto, InboxPageDto,
};
pub use terminal::{GhosttyEmulator, GhosttyTerminal, GhosttyTerminalApi, GhosttyTerminalEvent};
pub use workspaces::{
    CleanupArtifactDto, CleanupDirtyRepoWarningDto, CleanupTaskResultDto, RepoBasePinInputDto,
    RepoDiffDto, RepoDriftDisclosureDto, TaskArtifactLinkDto, TaskDiffResultDto, TaskDto,
    TaskPullRequestSummaryDto, TaskRepoDto, TaskSummaryDto, WorkspaceChatDriftResultDto,
    WorkspaceChatRepoRefDto, WorkspaceDto, WorkspaceHost, WorkspaceRepoDto, WorkspaceSummaryDto,
};

#[native_module("devcroft-next/native")]
fn native(registry: &mut Registry) {
    registry.module::<HostBridge>();
    registry.module::<InboxHost>();
    registry.module::<WorkspaceHost>();
    registry.module::<ThreadHost>();
    registry.module::<ContentHost>();
    registry.module::<TerminalHost>();
    registry.module::<wiki::WikiHost>();
    registry.module::<mermaid::DiagramRenderer>();
    registry.class::<EventSubscription>();
    registry.register::<GhosttyTerminal>();
}

#[cfg(target_os = "macos")]
#[native_components(macos)]
fn macos_components(components: &nsh_platform_macos::Components) {
    artifact_webview::register(components);
}
