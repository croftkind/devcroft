use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, mpsc};

use super::{DispatchTurnRequest, ProviderAdapter, ProviderEvent, ProviderTurnHandle};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScriptSpec {
    pub ack_delay_ms: u64,
    pub crash_before_ack: bool,
    pub chunks: Vec<ScriptChunk>,
    pub requests: Vec<ScriptRequest>,
    pub post_request_chunks: Vec<ScriptChunk>,
    pub fail_message: Option<String>,
    pub late_complete_after_cancel_ms: Option<u64>,
    pub native_conversation_id: Option<String>,
    pub native_turn_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptChunk {
    pub text: String,
    #[serde(default)]
    pub delay_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptRequest {
    pub native_request_id: String,
    #[serde(default = "default_request_kind")]
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub options: Vec<String>,
    #[serde(default)]
    pub duplicate_once: bool,
    #[serde(default)]
    pub delay_ms: u64,
}

fn default_request_kind() -> String {
    "permission".to_owned()
}

impl ScriptSpec {
    pub fn parse_or_default(spec_json: &str, prompt: &str, write_mode: &str) -> Result<Self> {
        let trimmed = spec_json.trim();
        if !trimmed.is_empty() {
            return serde_json::from_str(trimmed).context("parse scripted provider spec");
        }
        if write_mode == "read_only" {
            return Ok(Self {
                ack_delay_ms: 10,
                chunks: vec![
                    ScriptChunk {
                        text: format!("Read-only analysis for: {prompt}\n"),
                        delay_ms: 15,
                    },
                    ScriptChunk {
                        text: "No workspace files modified.".to_owned(),
                        delay_ms: 15,
                    },
                ],
                ..Self::default()
            });
        }
        Ok(Self {
            ack_delay_ms: 15,
            chunks: vec![
                ScriptChunk {
                    text: format!("Inspecting task for: {prompt}\n"),
                    delay_ms: 20,
                },
                ScriptChunk {
                    text: "Prepared patch; requesting confirmation before write.\n".to_owned(),
                    delay_ms: 20,
                },
            ],
            requests: vec![ScriptRequest {
                native_request_id: "req-confirm-write".to_owned(),
                kind: "permission".to_owned(),
                title: "Allow applying patch to task checkout?".to_owned(),
                detail: format!("Write turn for prompt: {prompt}"),
                options: vec!["approve".to_owned(), "deny".to_owned()],
                duplicate_once: false,
                delay_ms: 10,
            }],
            post_request_chunks: vec![ScriptChunk {
                text: "Applied approved changes and verified state.".to_owned(),
                delay_ms: 20,
            }],
            ..Self::default()
        })
    }
}

#[derive(Default)]
pub struct ScriptedProvider;

struct ScriptedTurnHandle {
    cancelled: Arc<AtomicBool>,
    cancel_notify: Arc<Notify>,
    answers: Arc<Mutex<HashMap<String, (String, String)>>>,
    answer_notify: Arc<Notify>,
}

impl ProviderTurnHandle for ScriptedTurnHandle {
    fn cancel(&self) -> Result<()> {
        self.cancelled.store(true, Ordering::Release);
        self.cancel_notify.notify_waiters();
        Ok(())
    }

    fn answer_request(
        &self,
        native_request_id: &str,
        decision: &str,
        answer_json: &str,
    ) -> Result<()> {
        self.answers.lock().expect("answers lock").insert(
            native_request_id.to_owned(),
            (decision.to_owned(), answer_json.to_owned()),
        );
        self.answer_notify.notify_waiters();
        Ok(())
    }
}

impl ProviderAdapter for ScriptedProvider {
    fn dispatch_turn(
        &self,
        req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<Box<dyn ProviderTurnHandle>> {
        let spec =
            ScriptSpec::parse_or_default(&req.script_spec_json, &req.prompt, &req.write_mode)?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let cancel_notify = Arc::new(Notify::new());
        let answers = Arc::new(Mutex::new(HashMap::new()));
        let answer_notify = Arc::new(Notify::new());

        let task_cancelled = Arc::clone(&cancelled);
        let task_cancel_notify = Arc::clone(&cancel_notify);
        let task_answers = Arc::clone(&answers);
        let task_answer_notify = Arc::clone(&answer_notify);

        tokio::spawn(async move {
            run_scripted_turn(
                req,
                spec,
                events,
                task_cancelled,
                task_cancel_notify,
                task_answers,
                task_answer_notify,
            )
            .await;
        });

        Ok(Box::new(ScriptedTurnHandle {
            cancelled,
            cancel_notify,
            answers,
            answer_notify,
        }))
    }
}

async fn sleep_or_cancel(delay_ms: u64, cancelled: &AtomicBool, cancel_notify: &Notify) -> bool {
    if cancelled.load(Ordering::Acquire) {
        return true;
    }
    if delay_ms == 0 {
        return false;
    }
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => cancelled.load(Ordering::Acquire),
        _ = cancel_notify.notified() => true,
    }
}

async fn run_scripted_turn(
    req: DispatchTurnRequest,
    spec: ScriptSpec,
    events: mpsc::UnboundedSender<ProviderEvent>,
    cancelled: Arc<AtomicBool>,
    cancel_notify: Arc<Notify>,
    answers: Arc<Mutex<HashMap<String, (String, String)>>>,
    answer_notify: Arc<Notify>,
) {
    if sleep_or_cancel(spec.ack_delay_ms, &cancelled, &cancel_notify).await {
        let _ = events.send(ProviderEvent::Cancelled);
        maybe_send_late_completion(&spec, &events).await;
        return;
    }
    if spec.crash_before_ack {
        let _ = events.send(ProviderEvent::Failed {
            message: "scripted provider crashed before ack".to_owned(),
        });
        return;
    }

    let native_conversation_id = spec
        .native_conversation_id
        .clone()
        .unwrap_or_else(|| format!("conv-{}", req.thread_id));
    let native_turn_id = spec
        .native_turn_id
        .clone()
        .unwrap_or_else(|| format!("turn-{}", req.attempt_id));
    let _ = events.send(ProviderEvent::Acknowledged {
        native_conversation_id,
        native_turn_id,
    });

    let mut assembled = String::new();
    for chunk in &spec.chunks {
        if sleep_or_cancel(chunk.delay_ms, &cancelled, &cancel_notify).await {
            let _ = events.send(ProviderEvent::Cancelled);
            maybe_send_late_completion(&spec, &events).await;
            return;
        }
        assembled.push_str(&chunk.text);
        let _ = events.send(ProviderEvent::TextDelta {
            text: chunk.text.clone(),
        });
    }

    for request in &spec.requests {
        if sleep_or_cancel(request.delay_ms, &cancelled, &cancel_notify).await {
            let _ = events.send(ProviderEvent::Cancelled);
            maybe_send_late_completion(&spec, &events).await;
            return;
        }
        let evt = ProviderEvent::RuntimeRequest {
            native_request_id: request.native_request_id.clone(),
            kind: request.kind.clone(),
            title: request.title.clone(),
            detail: request.detail.clone(),
            options: request.options.clone(),
        };
        let _ = events.send(evt.clone());
        if request.duplicate_once {
            let _ = events.send(evt);
        }

        let decision = loop {
            if cancelled.load(Ordering::Acquire) {
                let _ = events.send(ProviderEvent::Cancelled);
                maybe_send_late_completion(&spec, &events).await;
                return;
            }
            if let Some((decision, _answer_json)) = answers
                .lock()
                .expect("answers lock")
                .remove(&request.native_request_id)
            {
                break decision;
            }
            tokio::select! {
                _ = answer_notify.notified() => {}
                _ = cancel_notify.notified() => {}
            }
        };

        let note = format!("\n[request {} -> {decision}]\n", request.native_request_id);
        assembled.push_str(&note);
        let _ = events.send(ProviderEvent::TextDelta { text: note });
        if decision.eq_ignore_ascii_case("deny") || decision.eq_ignore_ascii_case("reject") {
            let _ = events.send(ProviderEvent::Failed {
                message: format!("request '{}' denied by user", request.native_request_id),
            });
            return;
        }
    }

    for chunk in &spec.post_request_chunks {
        if sleep_or_cancel(chunk.delay_ms, &cancelled, &cancel_notify).await {
            let _ = events.send(ProviderEvent::Cancelled);
            maybe_send_late_completion(&spec, &events).await;
            return;
        }
        assembled.push_str(&chunk.text);
        let _ = events.send(ProviderEvent::TextDelta {
            text: chunk.text.clone(),
        });
    }

    if let Some(err) = &spec.fail_message {
        let _ = events.send(ProviderEvent::Failed {
            message: err.clone(),
        });
        return;
    }

    let _ = events.send(ProviderEvent::Completed {
        final_text: assembled,
    });
}

async fn maybe_send_late_completion(
    spec: &ScriptSpec,
    events: &mpsc::UnboundedSender<ProviderEvent>,
) {
    if let Some(delay) = spec.late_complete_after_cancel_ms {
        tokio::time::sleep(Duration::from_millis(delay)).await;
        let _ = events.send(ProviderEvent::Completed {
            final_text: "late completion after cancel".to_owned(),
        });
    }
}
