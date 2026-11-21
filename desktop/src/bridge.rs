use devcroft_next_client::{HostClient, Paths};
use devcroft_next_protocol::{
    HostInfo,
    v1::{
        AnswerRequestRequest, CancelRunRequest, CloseTerminalRequest, EventEnvelope,
        GetThreadRequest, ListTerminalsRequest, OpenTerminalRequest, RunRecord,
        RuntimeRequestRecord, SampleDiffRequest, StartRunRequest, SubscribeEventsRequest,
        TerminalInfo, TimelineItem, WriteMode,
    },
};
use nsh_core::prelude::*;
use tokio_stream::StreamExt;

pub async fn connect_client_async() -> Result<(HostClient, HostInfo), String> {
    let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
    devcroft_next_client::connect_or_start_async(&paths)
        .await
        .map_err(|error| format!("{error:#}"))
}

pub async fn connect_existing_async() -> Result<Option<HostClient>, String> {
    let paths = Paths::from_environment().map_err(|error| format!("{error:#}"))?;
    HostClient::connect_existing(&paths)
        .await
        .map_err(|error| format!("{error:#}"))
}

/// Connection details reported by the local preview host.
#[derive(JsObject)]
pub struct Connection {
    pub host_id: String,
    pub channel: String,
    pub protocol_major: u32,
    pub checkout_strategy: String,
}

#[derive(JsObject)]
pub struct TimelineItemDto {
    pub item_id: String,
    pub thread_id: String,
    pub item_seq: i64,
    pub role: String,
    pub kind: String,
    pub content: String,
    pub run_id: String,
    pub created_at_ms: i64,
    pub metadata_json: String,
}

#[derive(JsObject)]
pub struct RunRecordDto {
    pub run_id: String,
    pub thread_id: String,
    pub task_id: String,
    pub provider_instance_id: String,
    pub model: String,
    pub write_mode: String,
    pub status: String,
    pub prompt: String,
    pub attempt_id: String,
    pub attempt_status: String,
    pub native_conversation_id: String,
    pub native_turn_id: String,
    pub error_message: String,
    pub created_at_ms: i64,
    pub acknowledged_at_ms: i64,
    pub completed_at_ms: i64,
}

#[derive(JsObject)]
pub struct RuntimeRequestDto {
    pub request_id: String,
    pub run_id: String,
    pub attempt_id: String,
    pub thread_id: String,
    pub native_request_id: String,
    pub kind: String,
    pub status: String,
    pub title: String,
    pub detail: String,
    pub options: Vec<String>,
    pub decision: String,
    pub answer_json: String,
}

#[derive(JsObject)]
pub struct ThreadSnapshotDto {
    pub thread_id: String,
    pub task_id: String,
    pub kind: String,
    pub revision: i64,
    pub high_water_seq: i64,
    pub items: Vec<TimelineItemDto>,
    pub runs: Vec<RunRecordDto>,
    pub pending_requests: Vec<RuntimeRequestDto>,
}

#[derive(JsObject)]
pub struct StartRunResultDto {
    pub run: Option<RunRecordDto>,
    pub user_item: Option<TimelineItemDto>,
    pub thread_revision: i64,
    pub deduplicated: bool,
}

#[derive(JsObject)]
pub struct EventEnvelopeDto {
    pub seq: i64,
    pub scope: String,
    pub kind: String,
    pub payload_json: String,
    pub resnapshot_required: bool,
}

#[derive(JsObject)]
pub struct TerminalInfoDto {
    pub terminal_id: String,
    pub cwd: String,
    pub cols: u32,
    pub rows: u32,
    pub label: String,
    pub alive: bool,
}

#[derive(JsObject)]
pub struct SampleDiffDto {
    pub title: String,
    pub unified_patch: String,
}

/// Active thread event stream subscription. Call `close()` or dispose to cancel.
#[class(interface)]
pub struct EventSubscription {
    task: Option<Spawned<()>>,
}

#[class]
impl EventSubscription {
    /// Cancels the underlying gRPC event stream.
    pub fn close(&mut self) {
        if let Some(task) = self.task.take() {
            task.cancel();
        }
    }
}

/// Connects the desktop to the local preview host over gRPC on its private UDS.
#[module]
pub struct PreviewHost;

#[module]
impl PreviewHost {
    /// Reports the running host's identity, starting the matching helper if needed.
    pub async fn connect() -> Result<Connection, String> {
        let info = background(async {
            let (_client, info) = connect_client_async().await?;
            Ok::<_, String>(info)
        })
        .await
        .map_err(|error| format!("connection worker: {error}"))??;
        let version = info.version.unwrap_or_default();
        Ok(Connection {
            host_id: info.host_id,
            channel: version.channel,
            protocol_major: version.protocol_major,
            checkout_strategy: info.checkout_strategy,
        })
    }

    /// Loads a thread's durable snapshot (timeline items, runs, and pending approvals).
    pub async fn get_thread(
        thread_id: String,
        limit: Option<i32>,
    ) -> Result<ThreadSnapshotDto, String> {
        let snap = background(async move {
            let (client, _) = connect_client_async().await?;
            let resp = client
                .thread_service()
                .get_thread(GetThreadRequest {
                    thread_id,
                    limit: limit.unwrap_or(50),
                    before_item_seq: 0,
                })
                .await
                .map_err(|e| e.message().to_owned())?
                .into_inner();
            Ok::<_, String>(resp)
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;

        Ok(ThreadSnapshotDto {
            thread_id: snap.thread_id,
            task_id: snap.task_id,
            kind: thread_kind_str(snap.kind),
            revision: snap.revision,
            high_water_seq: snap.high_water_seq,
            items: snap.items.into_iter().map(timeline_to_dto).collect(),
            runs: snap.runs.into_iter().map(run_to_dto).collect(),
            pending_requests: snap
                .pending_requests
                .into_iter()
                .map(request_to_dto)
                .collect(),
        })
    }

    /// Starts a host-backed run using a client-generated idempotency command ID.
    pub async fn start_run(
        command_id: String,
        thread_id: String,
        task_id: String,
        prompt: String,
        write_mode: String,
        script_spec_json: Option<String>,
    ) -> Result<StartRunResultDto, String> {
        let mode = match write_mode.as_str() {
            "write" => WriteMode::Write as i32,
            _ => WriteMode::ReadOnly as i32,
        };
        let resp = background(async move {
            let (client, _) = connect_client_async().await?;
            client
                .thread_service()
                .start_run(StartRunRequest {
                    command_id,
                    thread_id,
                    task_id,
                    provider_instance_id: "scripted-default".into(),
                    model: "scripted-v1".into(),
                    write_mode: mode,
                    prompt,
                    expected_revision: 0,
                    script_spec_json: script_spec_json.unwrap_or_default(),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;

        Ok(StartRunResultDto {
            run: resp.run.map(run_to_dto),
            user_item: resp.user_item.map(timeline_to_dto),
            thread_revision: resp.thread_revision,
            deduplicated: resp.deduplicated,
        })
    }

    /// Cancels a queued or active run on the host.
    pub async fn cancel_run(command_id: String, run_id: String) -> Result<RunRecordDto, String> {
        let resp = background(async move {
            let (client, _) = connect_client_async().await?;
            client
                .thread_service()
                .cancel_run(CancelRunRequest { command_id, run_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;
        resp.run
            .map(run_to_dto)
            .ok_or_else(|| "host omitted run record".to_owned())
    }

    /// Answers a pending permission or question request for an active run.
    pub async fn answer_request(
        command_id: String,
        request_id: String,
        decision: String,
        answer_json: Option<String>,
    ) -> Result<RuntimeRequestDto, String> {
        let resp = background(async move {
            let (client, _) = connect_client_async().await?;
            client
                .thread_service()
                .answer_request(AnswerRequestRequest {
                    command_id,
                    request_id,
                    decision,
                    answer_json: answer_json.unwrap_or_default(),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;
        resp.request
            .map(request_to_dto)
            .ok_or_else(|| "host omitted request record".to_owned())
    }

    /// Subscribes to live thread/workspace events starting after `after_seq`.
    pub async fn subscribe_events(
        scope: String,
        after_seq: i64,
        on_event: Callback<EventEnvelopeDto>,
        on_error: Callback<String>,
    ) -> Result<EventSubscription, String> {
        let mut stream = background(async move {
            let (client, _) = connect_client_async().await?;
            client
                .thread_service()
                .subscribe_events(SubscribeEventsRequest { scope, after_seq })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;

        let task = spawn(async move {
            while let Some(item) = stream.next().await {
                match item {
                    Ok(env) => on_event.post(event_to_dto(env)),
                    Err(status) => {
                        on_error.post(status.message().to_owned());
                        break;
                    }
                }
            }
        });

        Ok(EventSubscription { task: Some(task) })
    }

    /// Opens a host-owned PTY session.
    pub async fn open_terminal(
        cwd: Option<String>,
        cols: Option<u32>,
        rows: Option<u32>,
        label: Option<String>,
    ) -> Result<TerminalInfoDto, String> {
        let info = background(async move {
            let (client, _) = connect_client_async().await?;
            client
                .terminal_service()
                .open_terminal(OpenTerminalRequest {
                    cwd: cwd.unwrap_or_default(),
                    cols: cols.unwrap_or(80),
                    rows: rows.unwrap_or(24),
                    command: Vec::new(),
                    label: label.unwrap_or_else(|| "spike-shell".into()),
                })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;
        Ok(terminal_to_dto(info))
    }

    /// Lists live host-owned terminals for reconnect.
    pub async fn list_terminals() -> Result<Vec<TerminalInfoDto>, String> {
        let resp = background(async move {
            let (client, _) = connect_client_async().await?;
            client
                .terminal_service()
                .list_terminals(ListTerminalsRequest {})
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;
        Ok(resp.terminals.into_iter().map(terminal_to_dto).collect())
    }

    /// Closes a host-owned terminal session.
    pub async fn close_terminal(terminal_id: String) -> Result<bool, String> {
        let resp = background(async move {
            let (client, _) = connect_client_async().await?;
            client
                .terminal_service()
                .close_terminal(CloseTerminalRequest { terminal_id })
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;
        Ok(resp.closed)
    }

    /// Returns a sample unified patch from the host's workspace service for `DiffView`.
    pub async fn get_sample_diff() -> Result<SampleDiffDto, String> {
        let resp = background(async move {
            let (client, _) = connect_client_async().await?;
            client
                .workspace_service()
                .get_sample_diff(SampleDiffRequest {})
                .await
                .map(|r| r.into_inner())
                .map_err(|e| e.message().to_owned())
        })
        .await
        .map_err(|e| format!("worker: {e}"))??;
        Ok(SampleDiffDto {
            title: resp.title,
            unified_patch: resp.unified_patch,
        })
    }
}

fn thread_kind_str(kind: i32) -> String {
    match kind {
        1 => "discovery".into(),
        2 => "task_parent".into(),
        3 => "anchored_reply".into(),
        4 => "general".into(),
        _ => "unspecified".into(),
    }
}

fn write_mode_str(mode: i32) -> String {
    match mode {
        1 => "read_only".into(),
        2 => "write".into(),
        _ => "unspecified".into(),
    }
}

fn run_status_str(status: i32) -> String {
    match status {
        1 => "queued".into(),
        2 => "dispatching".into(),
        3 => "running".into(),
        4 => "waiting_for_input".into(),
        5 => "completed".into(),
        6 => "failed".into(),
        7 => "cancelled".into(),
        8 => "interrupted".into(),
        9 => "uncertain".into(),
        _ => "unspecified".into(),
    }
}

fn request_kind_str(kind: i32) -> String {
    match kind {
        1 => "permission".into(),
        2 => "question".into(),
        _ => "unspecified".into(),
    }
}

fn request_status_str(status: i32) -> String {
    match status {
        1 => "pending".into(),
        2 => "answered".into(),
        3 => "expired".into(),
        4 => "cancelled".into(),
        _ => "unspecified".into(),
    }
}

fn timeline_to_dto(item: TimelineItem) -> TimelineItemDto {
    TimelineItemDto {
        item_id: item.item_id,
        thread_id: item.thread_id,
        item_seq: item.item_seq,
        role: item.role,
        kind: item.kind,
        content: item.content,
        run_id: item.run_id,
        created_at_ms: item.created_at_ms,
        metadata_json: item.metadata_json,
    }
}

fn run_to_dto(run: RunRecord) -> RunRecordDto {
    RunRecordDto {
        run_id: run.run_id,
        thread_id: run.thread_id,
        task_id: run.task_id,
        provider_instance_id: run.provider_instance_id,
        model: run.model,
        write_mode: write_mode_str(run.write_mode),
        status: run_status_str(run.status),
        prompt: run.prompt,
        attempt_id: run.attempt_id,
        attempt_status: run.attempt_status,
        native_conversation_id: run.native_conversation_id,
        native_turn_id: run.native_turn_id,
        error_message: run.error_message,
        created_at_ms: run.created_at_ms,
        acknowledged_at_ms: run.acknowledged_at_ms,
        completed_at_ms: run.completed_at_ms,
    }
}

fn request_to_dto(req: RuntimeRequestRecord) -> RuntimeRequestDto {
    RuntimeRequestDto {
        request_id: req.request_id,
        run_id: req.run_id,
        attempt_id: req.attempt_id,
        thread_id: req.thread_id,
        native_request_id: req.native_request_id,
        kind: request_kind_str(req.kind),
        status: request_status_str(req.status),
        title: req.title,
        detail: req.detail,
        options: req.options,
        decision: req.decision,
        answer_json: req.answer_json,
    }
}

fn event_to_dto(env: EventEnvelope) -> EventEnvelopeDto {
    EventEnvelopeDto {
        seq: env.seq,
        scope: env.scope,
        kind: env.kind,
        payload_json: env.payload_json,
        resnapshot_required: env.resnapshot_required,
    }
}

fn terminal_to_dto(info: TerminalInfo) -> TerminalInfoDto {
    TerminalInfoDto {
        terminal_id: info.terminal_id,
        cwd: info.cwd,
        cols: info.cols,
        rows: info.rows,
        label: info.label,
        alive: info.alive,
    }
}
