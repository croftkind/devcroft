use crate::{
    ProviderTurnHandle, SessionCommand,
    process::{
        is_process_alive, is_process_group_alive, terminate_process_group,
        terminate_remaining_process_group,
    },
};
use anyhow::{Result, anyhow};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;
pub(crate) struct ProcessHandle {
    pub(crate) pid: u32,
    pub(crate) process_start_ms: Option<i64>,
    pub(crate) leader_reaped: Arc<AtomicBool>,
    pub(crate) group_alive: Arc<AtomicBool>,
    pub(crate) control_tx: mpsc::UnboundedSender<SessionCommand>,
    pub(crate) force_killed: Arc<AtomicBool>,
}

impl ProviderTurnHandle for ProcessHandle {
    fn cancel(&self) -> Result<()> {
        let _ = self.control_tx.send(SessionCommand::Cancel);
        Ok(())
    }

    fn force_kill(&self) -> Result<()> {
        self.force_killed.store(true, Ordering::Release);
        let _ = self.control_tx.send(SessionCommand::Shutdown(true));
        if self.pid != 0 && self.group_alive.load(Ordering::Acquire) {
            if !self.leader_reaped.load(Ordering::Acquire) {
                if is_process_alive(self.pid, self.process_start_ms)
                    || is_process_group_alive(self.pid)
                {
                    let _ = terminate_process_group(self.pid, Duration::from_millis(500));
                }
            } else if is_process_group_alive(self.pid) {
                let _ = terminate_remaining_process_group(self.pid, Duration::from_millis(500));
            }
        }
        Ok(())
    }

    fn answer_request(
        &self,
        native_request_id: &str,
        decision: &str,
        answer_json: &str,
    ) -> Result<()> {
        self.control_tx
            .send(SessionCommand::Answer(
                native_request_id.into(),
                decision.into(),
                answer_json.into(),
            ))
            .map_err(|_| anyhow!("provider turn loop is no longer running"))?;
        Ok(())
    }

    fn process_pid(&self) -> Option<u32> {
        (self.pid != 0 && self.group_alive.load(Ordering::Acquire)).then_some(self.pid)
    }
}
