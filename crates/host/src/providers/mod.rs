pub mod accounts;
pub mod scripted;

use anyhow::Result;
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub enum ProviderEvent {
    Acknowledged {
        native_conversation_id: String,
        native_turn_id: String,
    },
    TextDelta {
        text: String,
    },
    ToolActivity {
        summary: String,
    },
    RuntimeRequest {
        native_request_id: String,
        kind: String,
        title: String,
        detail: String,
        options: Vec<String>,
    },
    Completed {
        final_text: String,
    },
    Failed {
        message: String,
    },
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct DispatchTurnRequest {
    pub run_id: String,
    pub attempt_id: String,
    pub thread_id: String,
    pub prompt: String,
    pub write_mode: String,
    pub script_spec_json: String,
}

pub trait ProviderTurnHandle: Send + Sync {
    fn cancel(&self) -> Result<()>;
    fn answer_request(
        &self,
        native_request_id: &str,
        decision: &str,
        answer_json: &str,
    ) -> Result<()>;
}

pub trait ProviderAdapter: Send + Sync {
    fn dispatch_turn(
        &self,
        req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<Box<dyn ProviderTurnHandle>>;
}
