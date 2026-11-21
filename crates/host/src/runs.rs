use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use devcroft_next_protocol::v1::{
    AnswerRequestRequest, AnswerRequestResponse, CancelRunRequest, CancelRunResponse,
    EventEnvelope, GetThreadRequest, StartRunRequest, StartRunResponse, ThreadSnapshot,
};
use tokio::sync::{broadcast, mpsc};
use tokio_stream::wrappers::ReceiverStream;

use crate::{
    providers::{
        DispatchTurnRequest, ProviderAdapter, ProviderEvent, ProviderTurnHandle,
        scripted::ScriptedProvider,
    },
    store::{Store, StoreError, thread_scope},
};

pub struct RunOrchestrator {
    store: Arc<Store>,
    adapter: Arc<dyn ProviderAdapter>,
    events_tx: broadcast::Sender<EventEnvelope>,
    active_runs: Mutex<HashMap<String, Box<dyn ProviderTurnHandle>>>,
}

impl RunOrchestrator {
    pub fn new(store: Arc<Store>) -> Arc<Self> {
        let (events_tx, _) = broadcast::channel(1024);
        Arc::new(Self {
            store,
            adapter: Arc::new(ScriptedProvider),
            events_tx,
            active_runs: Mutex::new(HashMap::new()),
        })
    }

    pub fn reconcile_and_resume(self: &Arc<Self>) -> Result<(), StoreError> {
        let outcome = self.store.reconcile_on_startup()?;
        for event in outcome.events {
            let _ = self.events_tx.send(event);
        }
        for task_id in outcome.queued_task_ids {
            self.try_promote_queued(&task_id);
        }
        Ok(())
    }

    pub fn get_thread(&self, req: &GetThreadRequest) -> Result<ThreadSnapshot, StoreError> {
        self.store
            .get_thread(&req.thread_id, req.limit, req.before_item_seq)
    }

    pub fn start_run(
        self: &Arc<Self>,
        req: &StartRunRequest,
    ) -> Result<StartRunResponse, StoreError> {
        let outcome = self.store.start_run(req)?;
        for event in outcome.events {
            let _ = self.events_tx.send(event);
        }
        if let Some(dispatch) = outcome.dispatch {
            self.spawn_dispatch(dispatch);
        }
        Ok(outcome.response)
    }

    pub fn cancel_run(
        self: &Arc<Self>,
        req: &CancelRunRequest,
    ) -> Result<CancelRunResponse, StoreError> {
        let outcome = self.store.cancel_run(req)?;
        for event in outcome.events {
            let _ = self.events_tx.send(event);
        }
        let handle = self
            .active_runs
            .lock()
            .expect("active runs lock")
            .remove(&req.run_id);
        if let Some(handle) = handle {
            let _ = handle.cancel();
        }
        if let Some(run) = &outcome.response.run {
            if !run.task_id.is_empty() && !outcome.response.deduplicated {
                self.try_promote_queued(&run.task_id);
            }
        }
        Ok(outcome.response)
    }

    pub fn answer_request(
        self: &Arc<Self>,
        req: &AnswerRequestRequest,
    ) -> Result<AnswerRequestResponse, StoreError> {
        let outcome = self.store.answer_request(req)?;
        for event in outcome.events {
            let _ = self.events_tx.send(event);
        }
        if outcome.should_notify_provider {
            let guard = self.active_runs.lock().expect("active runs lock");
            if let Some(handle) = guard.get(&outcome.run_id) {
                let _ = handle.answer_request(
                    &outcome.native_request_id,
                    &req.decision,
                    &req.answer_json,
                );
            }
        }
        Ok(outcome.response)
    }

    pub fn subscribe_events(
        self: &Arc<Self>,
        scope: String,
        after_seq: i64,
    ) -> Result<ReceiverStream<Result<EventEnvelope, tonic::Status>>, StoreError> {
        let mut live_rx = self.events_tx.subscribe();
        let (resnapshot_required, replay) = self.store.replay_events(&scope, after_seq)?;
        let (tx, rx) = mpsc::channel(256);

        tokio::spawn(async move {
            if resnapshot_required {
                let _ = tx
                    .send(Ok(EventEnvelope {
                        seq: 0,
                        scope: scope.clone(),
                        kind: "resnapshot".to_owned(),
                        payload_json: "{\"reason\":\"cursor_pruned\"}".to_owned(),
                        resnapshot_required: true,
                    }))
                    .await;
                return;
            }

            let mut last_seq = after_seq;
            for evt in replay {
                if evt.seq > last_seq {
                    last_seq = evt.seq;
                }
                if tx.send(Ok(evt)).await.is_err() {
                    return;
                }
            }

            loop {
                match live_rx.recv().await {
                    Ok(evt) => {
                        if !scope_matches(&scope, &evt.scope) {
                            continue;
                        }
                        if evt.seq > 0 {
                            if evt.seq <= last_seq {
                                continue;
                            }
                            last_seq = evt.seq;
                        }
                        if tx.send(Ok(evt)).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let _ = tx
                            .send(Ok(EventEnvelope {
                                seq: 0,
                                scope: scope.clone(),
                                kind: "resnapshot".to_owned(),
                                payload_json: "{\"reason\":\"stream_lagged\"}".to_owned(),
                                resnapshot_required: true,
                            }))
                            .await;
                        break;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        Ok(ReceiverStream::new(rx))
    }

    fn spawn_dispatch(self: &Arc<Self>, dispatch: DispatchTurnRequest) {
        let (provider_tx, mut provider_rx) = mpsc::unbounded_channel();
        match self.adapter.dispatch_turn(dispatch.clone(), provider_tx) {
            Ok(handle) => {
                self.active_runs
                    .lock()
                    .expect("active runs lock")
                    .insert(dispatch.run_id.clone(), handle);
            }
            Err(error) => {
                if let Ok(Some((run, events))) = self.store.settle_run(
                    &dispatch.run_id,
                    &dispatch.attempt_id,
                    "failed",
                    "",
                    &format!("{error:#}"),
                ) {
                    for evt in events {
                        let _ = self.events_tx.send(evt);
                    }
                    self.try_promote_queued(&run.task_id);
                }
                return;
            }
        }

        let orchestrator = Arc::clone(self);
        tokio::spawn(async move {
            let mut buffered_text = String::new();
            let mut settled = false;
            while let Some(evt) = provider_rx.recv().await {
                match evt {
                    ProviderEvent::Acknowledged {
                        native_conversation_id,
                        native_turn_id,
                    } => {
                        if let Ok(Some((_run, events))) = orchestrator.store.mark_run_acknowledged(
                            &dispatch.run_id,
                            &dispatch.attempt_id,
                            &native_conversation_id,
                            &native_turn_id,
                        ) {
                            for evt in events {
                                let _ = orchestrator.events_tx.send(evt);
                            }
                        }
                    }
                    ProviderEvent::TextDelta { text } => {
                        buffered_text.push_str(&text);
                        let _ = orchestrator.events_tx.send(EventEnvelope {
                            seq: 0,
                            scope: thread_scope(&dispatch.thread_id),
                            kind: "stream_delta".to_owned(),
                            payload_json: serde_json::json!({
                                "run_id": dispatch.run_id,
                                "thread_id": dispatch.thread_id,
                                "delta": text,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        });
                    }
                    ProviderEvent::ToolActivity { summary } => {
                        let _ = orchestrator.events_tx.send(EventEnvelope {
                            seq: 0,
                            scope: thread_scope(&dispatch.thread_id),
                            kind: "tool_activity".to_owned(),
                            payload_json: serde_json::json!({
                                "run_id": dispatch.run_id,
                                "thread_id": dispatch.thread_id,
                                "summary": summary,
                            })
                            .to_string(),
                            resnapshot_required: false,
                        });
                    }
                    ProviderEvent::RuntimeRequest {
                        native_request_id,
                        kind,
                        title,
                        detail,
                        options,
                    } => {
                        if let Ok(Some((_req, events))) = orchestrator.store.record_runtime_request(
                            &dispatch.run_id,
                            &dispatch.attempt_id,
                            &native_request_id,
                            &kind,
                            &title,
                            &detail,
                            &options,
                        ) {
                            for evt in events {
                                let _ = orchestrator.events_tx.send(evt);
                            }
                        }
                    }
                    ProviderEvent::Completed { final_text } => {
                        let content = if final_text.is_empty() {
                            buffered_text.clone()
                        } else {
                            final_text
                        };
                        orchestrator.finish_run(
                            &dispatch.run_id,
                            &dispatch.attempt_id,
                            "completed",
                            &content,
                            "",
                        );
                        settled = true;
                        break;
                    }
                    ProviderEvent::Failed { message } => {
                        orchestrator.finish_run(
                            &dispatch.run_id,
                            &dispatch.attempt_id,
                            "failed",
                            &buffered_text,
                            &message,
                        );
                        settled = true;
                        break;
                    }
                    ProviderEvent::Cancelled => {
                        orchestrator.finish_run(
                            &dispatch.run_id,
                            &dispatch.attempt_id,
                            "cancelled",
                            &buffered_text,
                            "",
                        );
                        settled = true;
                        break;
                    }
                }
            }

            if !settled {
                orchestrator.finish_run(
                    &dispatch.run_id,
                    &dispatch.attempt_id,
                    "failed",
                    &buffered_text,
                    "provider stream closed before completion",
                );
            }
        });
    }

    fn finish_run(
        self: &Arc<Self>,
        run_id: &str,
        attempt_id: &str,
        terminal_status: &str,
        assistant_content: &str,
        error_message: &str,
    ) {
        self.active_runs
            .lock()
            .expect("active runs lock")
            .remove(run_id);
        if let Ok(Some((run, events))) = self.store.settle_run(
            run_id,
            attempt_id,
            terminal_status,
            assistant_content,
            error_message,
        ) {
            for evt in events {
                let _ = self.events_tx.send(evt);
            }
            self.try_promote_queued(&run.task_id);
        }
    }

    fn try_promote_queued(self: &Arc<Self>, task_id: &str) {
        if task_id.is_empty() {
            return;
        }
        if let Ok(Some((dispatch, events))) = self.store.promote_next_queued_writer(task_id) {
            for evt in events {
                let _ = self.events_tx.send(evt);
            }
            self.spawn_dispatch(dispatch);
        }
    }
}

fn scope_matches(subscription: &str, event_scope: &str) -> bool {
    subscription.is_empty() || subscription == "*" || subscription == event_scope
}
