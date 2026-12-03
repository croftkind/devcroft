use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Notify, mpsc};

use crate::{
    DispatchTurnRequest, ProviderAdapter, ProviderDriver, ProviderEvent, ProviderTurnHandle,
    RuntimeRequestKind, SandboxMode,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ScriptSpec {
    pub ack_delay_ms: u64,
    pub crash_before_ack: bool,
    pub chunks: Vec<ScriptChunk>,
    pub write_files_before_requests: Vec<ScriptFileWrite>,
    pub requests: Vec<ScriptRequest>,
    pub post_request_chunks: Vec<ScriptChunk>,
    pub write_files: Vec<ScriptFileWrite>,
    pub fail_message: Option<String>,
    pub late_complete_after_cancel_ms: Option<u64>,
    pub ignore_cancel: bool,
    pub emit_stop_unconfirmed: bool,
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
pub struct ScriptFileWrite {
    pub rel_path: String,
    pub content: String,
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
    pub fn parse_or_default(
        options_json: &str,
        prompt: &str,
        sandbox: &SandboxMode,
    ) -> Result<Self> {
        let trimmed = options_json.trim();
        if !trimmed.is_empty() && trimmed != "{}" {
            let value: Value =
                serde_json::from_str(trimmed).context("parse scripted provider options_json")?;
            if let Some(nested) = value.get("script_spec") {
                return serde_json::from_value(nested.clone())
                    .context("parse scripted provider script_spec");
            }
            return serde_json::from_value(value).context("parse scripted provider spec");
        }
        if matches!(sandbox, SandboxMode::ReadOnly { .. }) {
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
    force_killed: Arc<AtomicBool>,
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

    fn force_kill(&self) -> Result<()> {
        self.force_killed.store(true, Ordering::Release);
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
    fn driver(&self) -> ProviderDriver {
        ProviderDriver::Scripted
    }

    fn dispatch_turn(
        &self,
        req: DispatchTurnRequest,
        events: mpsc::UnboundedSender<ProviderEvent>,
    ) -> Result<Box<dyn ProviderTurnHandle>> {
        req.validate_sandbox_policy()?;
        let spec = ScriptSpec::parse_or_default(&req.options_json, &req.prompt, &req.sandbox)?;
        let cancelled = Arc::new(AtomicBool::new(false));
        let force_killed = Arc::new(AtomicBool::new(false));
        let cancel_notify = Arc::new(Notify::new());
        let answers = Arc::new(Mutex::new(HashMap::new()));
        let answer_notify = Arc::new(Notify::new());

        let task_cancelled = Arc::clone(&cancelled);
        let task_force_killed = Arc::clone(&force_killed);
        let task_cancel_notify = Arc::clone(&cancel_notify);
        let task_answers = Arc::clone(&answers);
        let task_answer_notify = Arc::clone(&answer_notify);

        tokio::spawn(async move {
            run_scripted_turn(
                req,
                spec,
                events,
                task_cancelled,
                task_force_killed,
                task_cancel_notify,
                task_answers,
                task_answer_notify,
            )
            .await;
        });

        Ok(Box::new(ScriptedTurnHandle {
            cancelled,
            force_killed,
            cancel_notify,
            answers,
            answer_notify,
        }))
    }
}

fn is_effectively_cancelled(
    cancelled: &AtomicBool,
    force_killed: &AtomicBool,
    ignore_cancel: bool,
) -> bool {
    force_killed.load(Ordering::Acquire) || (!ignore_cancel && cancelled.load(Ordering::Acquire))
}

async fn sleep_or_cancel(
    delay_ms: u64,
    cancelled: &AtomicBool,
    force_killed: &AtomicBool,
    ignore_cancel: bool,
    cancel_notify: &Notify,
) -> bool {
    if is_effectively_cancelled(cancelled, force_killed, ignore_cancel) {
        return true;
    }
    if delay_ms == 0 {
        return false;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_millis(delay_ms);
    loop {
        if is_effectively_cancelled(cancelled, force_killed, ignore_cancel) {
            return true;
        }
        let now = tokio::time::Instant::now();
        if now >= deadline {
            return is_effectively_cancelled(cancelled, force_killed, ignore_cancel);
        }
        tokio::select! {
            _ = tokio::time::sleep(deadline - now) => {
                return is_effectively_cancelled(cancelled, force_killed, ignore_cancel);
            }
            _ = cancel_notify.notified() => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_scripted_turn(
    req: DispatchTurnRequest,
    spec: ScriptSpec,
    events: mpsc::UnboundedSender<ProviderEvent>,
    cancelled: Arc<AtomicBool>,
    force_killed: Arc<AtomicBool>,
    cancel_notify: Arc<Notify>,
    answers: Arc<Mutex<HashMap<String, (String, String)>>>,
    answer_notify: Arc<Notify>,
) {
    if sleep_or_cancel(
        spec.ack_delay_ms,
        &cancelled,
        &force_killed,
        spec.ignore_cancel,
        &cancel_notify,
    )
    .await
    {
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
        .or_else(|| {
            req.resume_session
                .as_ref()
                .filter(|s| s.cwd == req.cwd)
                .map(|s| s.native_ref.clone())
        })
        .unwrap_or_else(|| format!("scripted-conv-{}", req.conversation_id));
    let native_turn_id = spec
        .native_turn_id
        .clone()
        .unwrap_or_else(|| format!("scripted-turn-{}", req.attempt_id));
    let _ = events.send(ProviderEvent::Acknowledged {
        native_conversation_id,
        native_turn_id,
        cwd: req.cwd.clone(),
    });

    let mut assembled = String::new();
    for chunk in &spec.chunks {
        if sleep_or_cancel(
            chunk.delay_ms,
            &cancelled,
            &force_killed,
            spec.ignore_cancel,
            &cancel_notify,
        )
        .await
        {
            let _ = events.send(ProviderEvent::Cancelled);
            maybe_send_late_completion(&spec, &events).await;
            return;
        }
        assembled.push_str(&chunk.text);
        let _ = events.send(ProviderEvent::TextDelta {
            text: chunk.text.clone(),
        });
    }

    if !spec.write_files_before_requests.is_empty() {
        if matches!(req.sandbox, SandboxMode::ReadOnly { .. }) {
            let _ = events.send(ProviderEvent::Failed {
                message: "scripted provider attempted write in read-only sandbox".to_owned(),
            });
            return;
        }
        for file_write in &spec.write_files_before_requests {
            if let Err(err) = apply_script_file_write(&req.cwd, &req.sandbox, file_write) {
                let _ = events.send(ProviderEvent::Failed {
                    message: format!("{err:#}"),
                });
                return;
            }
            let _ = events.send(ProviderEvent::ToolActivity {
                summary: format!("wrote {}", file_write.rel_path),
            });
        }
    }

    for request in &spec.requests {
        if sleep_or_cancel(
            request.delay_ms,
            &cancelled,
            &force_killed,
            spec.ignore_cancel,
            &cancel_notify,
        )
        .await
        {
            if spec.emit_stop_unconfirmed {
                let _ = events.send(ProviderEvent::StopUnconfirmed {
                    process_pid: 0,
                    message: "scripted stop could not be confirmed".to_owned(),
                });
                return;
            }
            let _ = events.send(ProviderEvent::Cancelled);
            maybe_send_late_completion(&spec, &events).await;
            return;
        }
        let kind = if request.kind.eq_ignore_ascii_case("question") {
            RuntimeRequestKind::Question
        } else {
            RuntimeRequestKind::Permission
        };
        let evt = ProviderEvent::RuntimeRequest {
            native_request_id: request.native_request_id.clone(),
            kind,
            title: request.title.clone(),
            detail: request.detail.clone(),
            options: request.options.clone(),
            metadata_json: "{}".to_owned(),
        };
        let _ = events.send(evt.clone());
        if request.duplicate_once {
            let _ = events.send(evt);
        }

        let decision = loop {
            if is_effectively_cancelled(&cancelled, &force_killed, spec.ignore_cancel) {
                if spec.emit_stop_unconfirmed {
                    let _ = events.send(ProviderEvent::StopUnconfirmed {
                        process_pid: 0,
                        message: "scripted stop could not be confirmed".to_owned(),
                    });
                    return;
                }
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
        if decision.eq_ignore_ascii_case("deny")
            || decision.eq_ignore_ascii_case("reject")
            || decision.eq_ignore_ascii_case("decline")
        {
            let _ = events.send(ProviderEvent::Failed {
                message: format!("request '{}' denied by user", request.native_request_id),
            });
            return;
        }
    }

    if !spec.write_files.is_empty() {
        if matches!(req.sandbox, SandboxMode::ReadOnly { .. }) {
            let _ = events.send(ProviderEvent::Failed {
                message: "scripted provider attempted write in read-only sandbox".to_owned(),
            });
            return;
        }
        for file_write in &spec.write_files {
            if let Err(err) = apply_script_file_write(&req.cwd, &req.sandbox, file_write) {
                let _ = events.send(ProviderEvent::Failed {
                    message: format!("{err:#}"),
                });
                return;
            }
            let _ = events.send(ProviderEvent::ToolActivity {
                summary: format!("wrote {}", file_write.rel_path),
            });
        }
    }

    for chunk in &spec.post_request_chunks {
        if sleep_or_cancel(
            chunk.delay_ms,
            &cancelled,
            &force_killed,
            spec.ignore_cancel,
            &cancel_notify,
        )
        .await
        {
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

    if spec.emit_stop_unconfirmed {
        let _ = events.send(ProviderEvent::StopUnconfirmed {
            process_pid: 0,
            message: "scripted stop could not be confirmed".to_owned(),
        });
        return;
    }

    let _ = events.send(ProviderEvent::Completed {
        final_text: assembled,
    });
}

fn apply_script_file_write(
    cwd: &Path,
    sandbox: &SandboxMode,
    write: &ScriptFileWrite,
) -> Result<()> {
    let target = normalize_lexical(&cwd.join(&write.rel_path));
    let canonical_cwd = fs::canonicalize(cwd)
        .with_context(|| format!("canonicalize scripted cwd {}", cwd.display()))?;
    let allowed_roots: Option<Vec<std::path::PathBuf>> = match sandbox {
        SandboxMode::ReadOnly { .. } => bail!("cannot write in read-only sandbox"),
        SandboxMode::WorkspaceWrite { writable_roots, .. } => {
            if writable_roots.is_empty() {
                Some(vec![canonical_cwd.clone()])
            } else {
                Some(
                    writable_roots
                        .iter()
                        .map(|p| fs::canonicalize(p).unwrap_or_else(|_| p.clone()))
                        .collect(),
                )
            }
        }
        SandboxMode::FullHostAccess => None,
    };
    let parent = target
        .parent()
        .context("script file write target has no parent")?;

    // Reject dangling or unresolvable symlinks both at the terminal target and in its parent chain.
    let resolved_parent = resolve_checked_path(parent, &write.rel_path)?;
    let resolved_target = if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            fs::canonicalize(&target).with_context(|| {
                format!(
                    "scripted write target '{}' is a dangling or unresolvable symlink",
                    write.rel_path
                )
            })?
        } else {
            resolved_parent.join(
                target
                    .file_name()
                    .context("script file write target missing file name")?,
            )
        }
    } else {
        resolved_parent.join(
            target
                .file_name()
                .context("script file write target missing file name")?,
        )
    };

    if let Some(allowed_roots) = allowed_roots
        && !allowed_roots
            .iter()
            .any(|root| resolved_parent.starts_with(root) && resolved_target.starts_with(root))
    {
        bail!(
            "scripted write target '{}' escapes writable roots",
            write.rel_path
        );
    }
    fs::create_dir_all(&resolved_parent)?;
    fs::write(&resolved_target, &write.content)
        .with_context(|| format!("write scripted file {}", resolved_target.display()))?;
    Ok(())
}

fn normalize_lexical(path: &Path) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = std::path::PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolves the deepest existing ancestor of `path` strictly via `fs::canonicalize` (never silently
/// falling back on dangling/unresolvable symlinks) and appends remaining non-existent segments.
fn resolve_checked_path(path: &Path, label: &str) -> Result<std::path::PathBuf> {
    let normalized = normalize_lexical(path);
    let mut cur = normalized;
    let mut tail = Vec::new();
    while fs::symlink_metadata(&cur).is_err() {
        let Some(name) = cur.file_name().map(std::ffi::OsStr::to_os_string) else {
            break;
        };
        tail.push(name);
        let Some(parent) = cur.parent() else {
            break;
        };
        cur = parent.to_path_buf();
    }
    let mut base = fs::canonicalize(&cur).with_context(|| {
        format!(
            "scripted write target '{label}' traverses a dangling or unresolvable symlink at {}",
            cur.display()
        )
    })?;
    for seg in tail.into_iter().rev() {
        base.push(seg);
    }
    Ok(base)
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
