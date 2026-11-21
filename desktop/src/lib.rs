mod bridge;
mod terminal;

use nsh_core::prelude::*;

pub use bridge::{
    Connection, EventEnvelopeDto, EventSubscription, PreviewHost, RunRecordDto, RuntimeRequestDto,
    SampleDiffDto, StartRunResultDto, TerminalInfoDto, ThreadSnapshotDto, TimelineItemDto,
};
pub use terminal::{GhosttyEmulator, GhosttyTerminal, GhosttyTerminalApi, GhosttyTerminalEvent};

#[native_module("devcroft-next/native")]
fn native(registry: &mut Registry) {
    registry.module::<PreviewHost>();
    registry.class::<EventSubscription>();
    registry.register::<GhosttyTerminal>();
}
