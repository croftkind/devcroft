#[cfg(target_os = "macos")]
mod artifact_webview;
mod bridge;
mod media;
mod mermaid;
mod terminal;
mod wiki;
mod workspaces;

use nsh_core::prelude::*;

pub use bridge::{
    AgentSessionDto, AgentSessionsDto, InboxCursorDto, InboxHost, InboxItemDto, InboxPageDto,
};
pub use bridge::{
    ArtifactBodyDto, ArtifactManifestEntryDto, ArtifactPreviewAssetDto, ArtifactPublicationDto,
    ArtifactRevisionDto, ArtifactSummaryDto, AttemptDto, BackgroundTaskDto, CancelAttemptResultDto,
    ColdWakeDto, ConnectionDto, ContentHost, ConversationSnapshotDto, ConversationSummaryDto,
    DataDirectoryInfoDto, DelegationDto, EnqueueWorkResultDto, EnvironmentInfoDto,
    EventEnvelopeDto, EventSubscription, FileEntryDto, HostBridge, ListFilesResultDto, ProfileDto,
    ProviderInstanceDto, ProviderInstanceInputDto, ReadFileResultDto, ResolveUncertainResultDto,
    RetryAttemptResultDto, RuntimeRequestDto, SaveFileResultDto, TerminalHost, TerminalInfoDto,
    ThreadHost, TimelineItemDto, WorkRequestDto,
};
pub use terminal::{GhosttyEmulator, GhosttyTerminal, GhosttyTerminalApi, GhosttyTerminalEvent};
pub use workspaces::{
    CheckoutRepoInputDto, CleanupArtifactDto, CleanupDirtyRepoWarningDto, CleanupSessionResultDto,
    RepoDiffDto, SessionDiffResultDto, SessionDto, SessionLinkedTaskDto, SessionRepoDto,
    SessionSummaryDto, TaskArtifactLinkDto, TaskCommentDto, TaskDetailDto, TaskHost,
    TaskProgressDto, TaskPullRequestLinkDto, TaskSessionLinkDto, TaskSummaryDto, TaskUpdateDto,
    WorkspaceDto, WorkspaceHost, WorkspaceRepoDto, WorkspaceSummaryDto,
};

#[native_module("devcroft/native")]
fn native(registry: &mut Registry) {
    registry.module::<HostBridge>();
    registry.module::<InboxHost>();
    registry.module::<WorkspaceHost>();
    registry.module::<TaskHost>();
    registry.module::<ThreadHost>();
    registry.module::<ContentHost>();
    registry.module::<TerminalHost>();
    registry.module::<wiki::WikiHost>();
    registry.module::<mermaid::DiagramRenderer>();
    registry.class::<EventSubscription>();
    registry.class::<bridge::DisplayObserver>();
    registry.register::<GhosttyTerminal>();
}

#[cfg(target_os = "macos")]
#[native_components(macos)]
fn macos_components(components: &nsh_platform_macos::Components) {
    artifact_webview::register(components);
}
