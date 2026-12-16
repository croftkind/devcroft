//! Shared turn boundaries for the two request/response transports.
use super::*;
use anyhow::ensure;

pub(super) fn apply_turn(req: &mut DispatchTurnRequest, turn: SendTurnRequest) -> Result<()> {
    let scope = turn.turn_scope_refresh_md.unwrap_or_default();
    ensure!(
        !req.launch_context
            .env_vars
            .contains_key("DEVCROFT_SESSION_ROOT")
            || !scope.trim().is_empty(),
        "missing current execution scope"
    );
    req.prompt = if scope.is_empty() || turn.prompt.trim() == "/compact" {
        turn.prompt
    } else {
        format!("{scope}\n\n## User request\n\n{}", turn.prompt)
    };
    req.attachments = turn.attachments;
    req.options_json = turn.options_json;
    Ok(())
}

// A command is only background work if it survives a successful turn boundary.
#[derive(Default)]
pub(super) struct Jobs {
    pending: BTreeMap<String, String>,
    live: std::collections::BTreeSet<String>,
}

type Events = mpsc::UnboundedSender<ProviderEvent>;
impl Jobs {
    pub fn start(&mut self, id: &str, title: &str) {
        if !id.is_empty() && !self.live.contains(id) {
            self.pending
                .insert(id.into(), title.chars().take(180).collect());
        }
    }
    pub fn publish(&mut self, events: &Events) {
        for (task_id, title) in std::mem::take(&mut self.pending) {
            self.live.insert(task_id.clone());
            let _ = events.send(ProviderEvent::BackgroundTaskStarted {
                task_id,
                kind: "command".into(),
                title,
            });
        }
    }
    pub fn finish(&mut self, id: &str, status: &str, events: &Events) {
        self.pending.remove(id);
        if self.live.remove(id) {
            let _ = events.send(ProviderEvent::BackgroundTaskCompleted {
                task_id: id.into(),
                status: status.into(),
                summary: String::new(),
            });
        }
    }
    pub fn outstanding(&self) -> bool {
        !self.pending.is_empty() || !self.live.is_empty()
    }
}

pub(super) fn settle(events: &Events, persistent: bool, outcome: ProviderEvent) {
    use ProviderEvent::*;
    if !persistent {
        let _ = events.send(outcome);
        return;
    }
    match outcome {
        StopUnconfirmed {
            process_pid,
            message,
        } => {
            let _ = events.send(SessionStopUnconfirmed {
                process_pid,
                message,
            });
            return;
        }
        Cancelled => {
            let _ = events.send(TurnCancelled);
        }
        Failed { message } => {
            let _ = events.send(TurnFailed { message });
        }
        SessionClosed => {}
        _ => unreachable!("nonterminal RPC outcome"),
    }
    let _ = events.send(SessionClosed);
}
