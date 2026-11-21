mod bridge;
mod terminal;
mod workspaces;

use nsh_core::prelude::*;

pub use bridge::{
    Connection, EventEnvelopeDto, EventSubscription, PreviewHost, RunRecordDto, RuntimeRequestDto,
    SampleDiffDto, StartRunResultDto, TerminalInfoDto, ThreadSnapshotDto, TimelineItemDto,
};
pub use terminal::{GhosttyEmulator, GhosttyTerminal, GhosttyTerminalApi, GhosttyTerminalEvent};
pub use workspaces::{
    TaskCheckoutDto, TaskDto, TaskSummaryDto, WorkspaceDto, WorkspaceHost, WorkspaceRepositoryDto,
    WorkspaceSummaryDto,
};

#[native_module("devcroft-next/native")]
fn native(registry: &mut Registry) {
    registry.module::<PreviewHost>();
    registry.module::<WorkspaceHost>();
    registry.class::<EventSubscription>();
    registry.register::<GhosttyTerminal>();
}
