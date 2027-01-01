use devcroft_agent_runtime::*;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, path::Path, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    time::timeout,
};

fn start(dir: &Path, driver: ProviderDriver) -> StartSessionRequest {
    StartSessionRequest {
        owner_attempt_id: "owner".into(),
        conversation_id: "conversation".into(),
        provider_instance_id: "instance".into(),
        account: ProfileAccountConfig::for_driver(driver),
        cwd: dir.into(),
        approval_policy: ApprovalPolicy::Never,
        model: None,
        effort: None,
        launch_context: Default::default(),
        resume_session: None,
        mcp_servers: vec![],
        options_json: String::new(),
    }
}
fn turn(id: &str) -> SendTurnRequest {
    SendTurnRequest {
        request_id: id.into(),
        turn_scope_refresh_md: Some(format!("scope-{id}")),
        prompt: "hello".into(),
        ..Default::default()
    }
}
async fn next(rx: &mut mpsc::UnboundedReceiver<ProviderEvent>) -> ProviderEvent {
    timeout(Duration::from_secs(5), async {
        loop {
            match rx.recv().await.unwrap() {
                ProviderEvent::UsageUpdated(_) | ProviderEvent::ProcessStarted { .. } => continue,
                event => return event,
            }
        }
    })
    .await
    .unwrap()
}

#[test]
fn resident_launch_omits_mutable_scope() {
    let input = LaunchContextInput {
        session_repos_root: Some("/tmp".into()),
        locked_repos: vec!["current-lock".into()],
        linked_tasks_md: Some("linked-task".into()),
        ..Default::default()
    };
    let (launch, scope) = LaunchContextMaterializer::materialize_session(&input).unwrap();
    assert!(!launch.developer_instructions.contains("current-lock"));
    assert!(scope.contains("current-lock"));
    assert!(scope.contains("[label](repo/path/to/file)"));
    assert!(scope.contains("chat_markdown"));
    assert!(scope.contains("linked-task"));
    assert!(!launch.developer_instructions.contains("linked-task"));
    assert!(
        LaunchContextMaterializer::materialize(&input)
            .unwrap()
            .developer_instructions
            .contains("current-lock")
    );
}

fn mock(dir: &Path, body: &str) -> ClaudeAdapter {
    let script = dir.join("claude");
    fs::write(
        &script,
        format!(
            r#"#!/usr/bin/env python3
import json,sys,subprocess
def send(**kw): print(json.dumps(kw),flush=True)
def read(): return json.loads(input())
assert '--replay-user-messages' in sys.argv
assert read()['request']['hooks']['PreToolUse']
send(type='control_response',response=dict(subtype='success',request_id='init',response={{}}))
def replay(x):
    send(type='system',subtype='init',session_id='session')
    send(type='user',isReplay=True,uuid=x['uuid'])
def result(text):send(type='result',subtype='success',result=text)
x=read()
assert 'scope-first' in x['message']['content']
if 'previous context' in x['message']['content']:
    assert x['message']['content'].count('previous context') == 1
    assert x['message']['content'].endswith('scope-first and all tasks\n\nhello')
replay(x)
send(type='system',subtype='task_started',task_id='bg',task_type='local_bash')
result('first')
{body}
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    ClaudeAdapter::with_binary(script)
}

async fn launch(
    dir: &Path,
    body: &str,
) -> (
    ProviderSessionHandle,
    mpsc::UnboundedReceiver<ProviderEvent>,
) {
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut req = start(dir, ProviderDriver::Claude);
    req.launch_context.session_fallback_scope = Some("scope-first and all tasks".into());
    req.launch_context.conversation_handoff = Some("previous context".into());
    let handle = mock(dir, body).start_session(req, tx).unwrap();
    handle.send_turn(turn("first")).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged {
            fresh_session: true,
            ..
        }
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::BackgroundTaskStarted { .. }
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted { .. }
    ));
    (handle, rx)
}

#[tokio::test]
async fn resident_claude_drains_stderr_and_preserves_text_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, mut rx) = launch(dir.path(), r#"
replay(read())
sys.stderr.write('x' * 1024 * 1024)
sys.stderr.flush()
send(type='assistant',message=dict(content=[dict(type='text',text='streamed')]))
result('')
replay(read())
send(type='result',subtype='error',is_error=True,result='fallback',errors=['first error','second error'])
sys.stdin.read()
"#).await;
    handle.send_turn(turn("second")).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged {
            fresh_session: false,
            ..
        }
    ));
    assert!(matches!(next(&mut rx).await, ProviderEvent::TextDelta { text } if text == "streamed"));
    assert_eq!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted {
            final_text: "streamed".into()
        }
    );
    handle.send_turn(turn("third")).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged {
            fresh_session: false,
            ..
        }
    ));
    assert_eq!(
        next(&mut rx).await,
        ProviderEvent::TurnFailed {
            message: "first error".into()
        }
    );
    handle.shutdown(false).unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
}

#[tokio::test]
async fn replay_race_and_never_policy_hold_output_and_tools_until_admission() {
    let dir = tempfile::tempdir().unwrap();
    let (handle,mut rx)=launch(dir.path(),r#"
y=read()
assert 'scope-second' in y['message']['content'] and 'scope-first' not in y['message']['content']
send(type='system',subtype='task_notification',task_id='bg',status='completed')
replay(y)
result('second')
send(type='assistant',message=dict(content=[dict(type='text',text='wake')]))
send(type='control_request',request_id='g',request=dict(subtype='hook_callback',callback_id='guard'))
assert read()['response']['request_id']=='g'
send(type='control_request',request_id='b',request=dict(subtype='can_use_tool',tool_name='Bash',input=dict(command='echo ok')))
assert read()['response']['response']['behavior']=='allow'
open('allowed','w').close()
send(type='control_request',request_id='q',request=dict(subtype='can_use_tool',tool_name='AskUserQuestion',input=dict(questions=[dict(question='OK?')])))
assert read()['response']['response']['updatedInput']['answers']['OK?']=='yes'
result('done')
sys.stdin.read()
"#).await;
    handle.send_turn(turn("second")).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::BackgroundTaskCompleted { .. }
    ));
    assert!(
        matches!(next(&mut rx).await,ProviderEvent::Acknowledged{native_turn_id,..} if native_turn_id=="second")
    );
    assert!(
        matches!(next(&mut rx).await,ProviderEvent::TurnCompleted{final_text} if final_text=="second")
    );
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::ProactiveTurnPending { .. }
    ));
    assert!(timeout(Duration::from_millis(80), rx.recv()).await.is_err());
    assert!(!dir.path().join("allowed").exists());
    handle.admit_proactive_turn().unwrap();
    assert!(matches!(next(&mut rx).await,ProviderEvent::TextDelta{text} if text=="wake"));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::RuntimeRequest {
            kind: RuntimeRequestKind::Question,
            ..
        }
    ));
    handle
        .answer_request("q", "answer", r#"{"OK?":"yes"}"#)
        .unwrap();
    assert!(
        matches!(next(&mut rx).await,ProviderEvent::TurnCompleted{final_text} if final_text=="done")
    );
    handle.shutdown(false).unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
}

#[tokio::test]
async fn deny_never_authorizes_a_spontaneous_control_request() {
    let dir = tempfile::tempdir().unwrap();
    let (handle,mut rx)=launch(dir.path(),r#"
send(type='control_request',request_id='b',request=dict(subtype='can_use_tool',tool_name='Bash',input={}))
if read()['response']['response']['behavior']=='allow':open('allowed','w').close()
"#).await;
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::ProactiveTurnPending { .. }
    ));
    handle.deny_proactive_turn().unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
    assert!(!dir.path().join("allowed").exists());
}

#[tokio::test]
async fn unexpected_eof_reaps_background_descendant() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, mut rx) = launch(
        dir.path(),
        "subprocess.Popen(['sleep','30'],stdout=subprocess.DEVNULL)",
    )
    .await;
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::TurnFailed { .. }
    ));
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
    assert!(!is_process_group_alive(handle.process_pid().unwrap()));
}

#[tokio::test]
async fn scripted_delayed_effects_stop_and_unconfirmed_shutdown() {
    let dir = tempfile::tempdir().unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut start = start(dir.path(), ProviderDriver::Scripted);
    start.mcp_servers.push(McpServerSpec::http(
        "devcroft",
        format!("http://{}/mcp/test", listener.local_addr().unwrap()),
    ));
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = ScriptedProvider.start_session(start, tx).unwrap();
    let mut req = turn("first");
    req.options_json=json!({"emit_stop_unconfirmed":true,"background_tasks":[
 {"task_id":"slow","delay_ms":30000},
 {"task_id":"fast","delay_ms":100,"write_files":[{"rel_path":"late","content":"ok"}],"mcp_call":{"name":"ping","arguments":{}},"proactive_text":"done"}]}).to_string();
    handle.send_turn(req).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged { .. }
    ));
    for _ in 0..2 {
        assert!(matches!(
            next(&mut rx).await,
            ProviderEvent::BackgroundTaskStarted { .. }
        ));
    }
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted { .. }
    ));
    assert!(!dir.path().join("late").exists());
    handle.stop_task("slow").unwrap();
    assert!(
        matches!(next(&mut rx).await,ProviderEvent::BackgroundTaskCompleted{status,..} if status=="stopped")
    );
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::BackgroundTaskUpdated { .. }
    ));
    let (mut conn, _) = timeout(Duration::from_secs(3), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut bytes = vec![0; 2048];
    let mut n = 0;
    while !String::from_utf8_lossy(&bytes[..n]).contains("tools/call") {
        let read = conn.read(&mut bytes[n..]).await.unwrap();
        assert!(read > 0);
        n += read;
    }
    conn.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"result\":{}}")
        .await
        .unwrap();
    drop(conn);
    assert!(
        matches!(next(&mut rx).await,ProviderEvent::BackgroundTaskCompleted{status,..} if status=="completed")
    );
    assert_eq!(fs::read_to_string(dir.path().join("late")).unwrap(), "ok");
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::ProactiveTurnPending { .. }
    ));
    handle.admit_proactive_turn().unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::TextDelta { .. }
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted { .. }
    ));
    handle.shutdown(false).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::SessionStopUnconfirmed { .. }
    ));
}

#[tokio::test]
async fn stopping_background_work_preserves_foreground_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let (handle, mut rx) = launch(
        dir.path(),
        r#"
replay(read())
assert read()['request']==dict(subtype='stop_task',task_id='bg')
send(type='system',subtype='task_notification',task_id='bg',status='stopped')
assert read()['request']['subtype']=='interrupt'
result('interrupted')
sys.stdin.read()
"#,
    )
    .await;
    handle.send_turn(turn("second")).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged { .. }
    ));
    handle.stop_task("bg").unwrap();
    assert!(
        matches!(next(&mut rx).await,ProviderEvent::BackgroundTaskCompleted{status,..} if status=="stopped")
    );
    handle.cancel_turn().unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::TurnCancelled);
    handle.shutdown(false).unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
}

fn mock_codex(dir: &Path, body: &str) -> CodexAdapter {
    let script = dir.join("codex");
    fs::write(
        &script,
        format!(
            r#"#!/usr/bin/env python3
import json, sys
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
def read():
    line = sys.stdin.readline()
    return json.loads(line) if line else None
turn_no = 0
while True:
    msg = read()
    if msg is None:
        break
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"serverInfo": {{"name": "mock-codex"}}}}}})
    elif method == "skills/extraRoots/set":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method in ("thread/start", "thread/resume"):
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"thread": {{"id": "thr-1"}}}}}})
    elif method == "account/rateLimits/read":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method == "turn/start":
        turn_no += 1
        prompt = params["input"][0]["text"]
        tid = f"turn-{{turn_no}}"
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"turn": {{"id": tid}}}}}})
        if turn_no == 1:
            assert prompt.endswith("scope-first\n\nhello"), prompt
            send({{"jsonrpc": "2.0", "method": "item/started", "params": {{"threadId": "thr-1", "turnId": tid, "item": {{"id": "cmd-bg", "type": "commandExecution", "command": "sleep 30"}}}}}})
            send({{"jsonrpc": "2.0", "method": "item/agentMessage/delta", "params": {{"threadId": "thr-1", "turnId": tid, "delta": "launched"}}}})
            send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"threadId": "thr-1", "turn": {{"id": tid, "status": "completed"}}}}}})
{body}
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    CodexAdapter::with_binary(script)
}

#[tokio::test]
async fn codex_persistent_session_tracks_background_command_followup_and_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let clean_marker = dir.path().join("cleaned");
    let rejected_marker = dir.path().join("rejected");
    let adapter = mock_codex(
        dir.path(),
        &format!(
            r#"            send({{"jsonrpc": "2.0", "id": 99, "method": "item/commandExecution/requestApproval", "params": {{"threadId": "thr-1", "turnId": "turn-1", "command": "echo late"}}}})
            err = read()
            assert err["id"] == 99 and err["error"]["code"] == -32600
            open({rejected_marker:?}, "w").write("ok")
        elif turn_no == 2:
            assert "scope-second" in prompt and "scope-first" not in prompt
            send({{"jsonrpc": "2.0", "method": "item/completed", "params": {{"threadId": "thr-1", "turnId": "turn-1", "item": {{"id": "cmd-bg", "type": "commandExecution", "status": "completed"}}}}}})
            send({{"jsonrpc": "2.0", "method": "item/started", "params": {{"threadId": "thr-1", "turnId": tid, "item": {{"id": "cmd-bg-2", "type": "commandExecution", "command": "sleep 60"}}}}}})
            send({{"jsonrpc": "2.0", "method": "turn/completed", "params": {{"threadId": "thr-1", "turn": {{"id": tid, "status": "completed"}}}}}})
    elif method == "thread/backgroundTerminals/clean":
        assert params["threadId"] == "thr-1"
        open({clean_marker:?}, "w").write("ok")
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
        break"#
        ),
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter
        .start_session(start(dir.path(), ProviderDriver::Codex), tx)
        .unwrap();
    handle.send_turn(turn("first")).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged {
            fresh_session: true,
            ..
        }
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::ToolCallStarted { .. }
    ));
    assert!(matches!(next(&mut rx).await, ProviderEvent::TextDelta { text } if text == "launched"));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::BackgroundTaskStarted { task_id, kind, title }
            if task_id == "cmd-bg" && kind == "command" && title == "sleep 30"
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted { final_text } if final_text == "launched"
    ));
    timeout(Duration::from_secs(3), async {
        while !rejected_marker.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    handle.send_turn(turn("second")).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged {
            fresh_session: false,
            ..
        }
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::BackgroundTaskCompleted { task_id, status, .. }
            if task_id == "cmd-bg" && status == "completed"
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::ToolCallStarted { .. }
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::BackgroundTaskStarted { task_id, .. } if task_id == "cmd-bg-2"
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted { .. }
    ));

    handle.cancel_turn().unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::TurnCancelled);
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
    assert_eq!(fs::read_to_string(&clean_marker).unwrap(), "ok");
}

#[tokio::test]
async fn resident_codex_compacts_the_active_thread_on_followup() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = mock_codex(
        dir.path(),
        r#"        else:
            raise AssertionError("compact must not be sent as a user turn")
    elif method == "thread/compact/start":
        assert params == {"threadId": "thr-1"}
        send({"method":"turn/started","params":{"threadId":"thr-1","turn":{"id":"compact-1"}}})
        send({"id":mid,"result":{}})
        send({"method":"turn/completed","params":{"threadId":"thr-1","turn":{"id":"compact-1","status":"completed"}}})
    elif method == "thread/backgroundTerminals/clean":
        send({"id":mid,"result":{}})"#,
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter
        .start_session(start(dir.path(), ProviderDriver::Codex), tx)
        .unwrap();
    handle.send_turn(turn("first")).unwrap();
    while !matches!(next(&mut rx).await, ProviderEvent::TurnCompleted { .. }) {}
    handle
        .send_turn(SendTurnRequest {
            prompt: "/compact".into(),
            ..turn("second")
        })
        .unwrap();
    assert!(
        matches!(next(&mut rx).await, ProviderEvent::Acknowledged { native_turn_id, .. } if native_turn_id == "compact-1")
    );
    assert_eq!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted {
            final_text: String::new()
        }
    );
    handle.shutdown(false).unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
}

#[tokio::test]
async fn codex_unconfirmed_background_cleanup_emits_session_stop_unconfirmed() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = mock_codex(
        dir.path(),
        r#"    elif method == "thread/backgroundTerminals/clean":
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32000, "message": "terminal still running"}})
        break"#,
    );
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter
        .start_session(start(dir.path(), ProviderDriver::Codex), tx)
        .unwrap();
    handle.send_turn(turn("first")).unwrap();
    loop {
        if matches!(next(&mut rx).await, ProviderEvent::TurnCompleted { .. }) {
            break;
        }
    }
    handle.cancel_turn().unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::SessionStopUnconfirmed { .. }
    ));
}

fn mock_antigravity(dir: &Path, body: &str) -> AntigravityAdapter {
    let script = dir.join("agy");
    fs::write(
        &script,
        format!(
            r#"#!/usr/bin/env python3
import json, sys
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
def read():
    line = sys.stdin.readline()
    return json.loads(line) if line else None
turn_no = 0
while True:
    msg = read()
    if msg is None:
        break
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"protocolVersion": 1, "agentCapabilities": {{"loadSession": True, "sessionCapabilities": {{"close": {{}}}}}}}}}})
    elif method == "session/new":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"sessionId": "agy-1", "configOptions": [{{"category": "mode", "id": "mode", "currentValue": "auto", "options": [{{"value": "auto", "name": "Auto"}}]}}]}}}})
    elif method == "session/set_config_option":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method == "session/prompt":
        turn_no += 1
        prompt = params["prompt"][0]["text"]
        if turn_no == 1:
            assert prompt.endswith("scope-first\n\nhello"), prompt
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-1", "update": {{"sessionUpdate": "tool_call", "toolCallId": "tc-bg", "name": "run_command", "kind": "execute", "status": "in_progress", "rawInput": {{"CommandLine": "sleep 30"}}}}}}}})
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-1", "update": {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": "started"}}}}}}}})
            send({{"jsonrpc": "2.0", "id": mid, "result": {{"stopReason": "end_turn"}}}})
{body}
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let data_root = dir.join("data");
    fs::create_dir_all(&data_root).unwrap();
    AntigravityAdapter::with_binary(data_root, script)
}

#[tokio::test]
async fn antigravity_persistent_session_tracks_background_tool_followup_and_session_close() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("repo");
    fs::create_dir_all(&repo_dir).unwrap();
    let agy_home = dir.path().join("agy-home");
    fs::create_dir_all(agy_home.join(".gemini/antigravity-cli")).unwrap();
    let close_marker = dir.path().join("closed");
    let rejected_marker = dir.path().join("rejected");
    let adapter = mock_antigravity(
        dir.path(),
        &format!(
            r#"            send({{"jsonrpc": "2.0", "id": 77, "method": "session/request_permission", "params": {{"sessionId": "agy-1", "toolCall": {{"kind": "execute"}}, "options": []}}}})
            err = read()
            assert err["id"] == 77 and err["error"]["code"] == -32601
            open({rejected_marker:?}, "w").write("ok")
        elif turn_no == 2:
            assert "scope-second" in prompt and "scope-first" not in prompt
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-1", "update": {{"sessionUpdate": "tool_call_update", "toolCallId": "tc-bg", "status": "completed"}}}}}})
            send({{"jsonrpc": "2.0", "method": "session/update", "params": {{"sessionId": "agy-1", "update": {{"sessionUpdate": "agent_message_chunk", "content": {{"type": "text", "text": "finished"}}}}}}}})
            send({{"jsonrpc": "2.0", "id": mid, "result": {{"stopReason": "end_turn"}}}})
    elif method == "session/close":
        assert params["sessionId"] == "agy-1"
        open({close_marker:?}, "w").write("ok")
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
        break"#
        ),
    );
    let mut req = start(&repo_dir, ProviderDriver::Antigravity);
    req.account.home_dir = Some(agy_home);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter.start_session(req, tx).unwrap();
    handle.send_turn(turn("first")).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged {
            fresh_session: true,
            ..
        }
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::ToolCallStarted { .. }
    ));
    assert!(matches!(next(&mut rx).await, ProviderEvent::TextDelta { text } if text == "started"));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::BackgroundTaskStarted { task_id, kind, title }
            if task_id == "tc-bg" && kind == "command" && title == "sleep 30"
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted { final_text } if final_text == "started"
    ));
    timeout(Duration::from_secs(3), async {
        while !rejected_marker.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    handle.send_turn(turn("second")).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged {
            fresh_session: false,
            ..
        }
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::BackgroundTaskCompleted { task_id, status, .. }
            if task_id == "tc-bg" && status == "completed"
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::ToolCallFinished { tool_call_id, .. } if tool_call_id == "tc-bg"
    ));
    assert!(matches!(next(&mut rx).await, ProviderEvent::TextDelta { text } if text == "finished"));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted { final_text } if final_text == "finished"
    ));

    handle.shutdown(false).unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
    assert_eq!(fs::read_to_string(&close_marker).unwrap(), "ok");
}

#[tokio::test]
async fn antigravity_missing_session_close_emits_session_stop_unconfirmed() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("repo");
    fs::create_dir_all(&repo_dir).unwrap();
    let agy_home = dir.path().join("agy-home");
    fs::create_dir_all(agy_home.join(".gemini/antigravity-cli")).unwrap();
    let adapter = mock_antigravity(
        dir.path(),
        r#"    elif method == "session/close":
        sys.exit(0)"#,
    );
    let mut req = start(&repo_dir, ProviderDriver::Antigravity);
    req.account.home_dir = Some(agy_home);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter.start_session(req, tx).unwrap();
    handle.send_turn(turn("first")).unwrap();
    loop {
        if matches!(next(&mut rx).await, ProviderEvent::TurnCompleted { .. }) {
            break;
        }
    }
    handle.cancel_turn().unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::SessionStopUnconfirmed { .. }
    ));
}

#[tokio::test]
async fn antigravity_forced_shutdown_confirms_stop_without_session_close() {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("repo");
    fs::create_dir_all(&repo_dir).unwrap();
    let agy_home = dir.path().join("agy-home");
    fs::create_dir_all(agy_home.join(".gemini/antigravity-cli")).unwrap();
    let adapter = mock_antigravity(
        dir.path(),
        r#"    elif method == "session/close":
        raise AssertionError("session/close must not be called on forced shutdown")"#,
    );
    let mut req = start(&repo_dir, ProviderDriver::Antigravity);
    req.account.home_dir = Some(agy_home);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter.start_session(req, tx).unwrap();
    handle.send_turn(turn("first")).unwrap();
    loop {
        if matches!(next(&mut rx).await, ProviderEvent::TurnCompleted { .. }) {
            break;
        }
    }
    handle.shutdown(true).unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
}

#[tokio::test]
async fn claude_large_developer_instructions_uses_prompt_file() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("prompt_len.txt");
    let script = dir.path().join("claude-large");
    fs::write(
        &script,
        format!(
            r#"#!/usr/bin/env python3
import json, sys
assert "--append-system-prompt" not in sys.argv
idx = sys.argv.index("--append-system-prompt-file")
prompt_path = sys.argv[idx + 1]
content = open(prompt_path, "r").read()
open({marker:?}, "w").write(str(len(content)))
def send(**kw): print(json.dumps(kw), flush=True)
init = json.loads(input())
send(type="control_response", response=dict(subtype="success", request_id=init["request_id"], response={{}}))
user = json.loads(input())
send(type="system", subtype="init", session_id="sid-large")
send(type="result", subtype="success", result="ok-large")
"#
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let adapter = ClaudeAdapter::with_binary(&script);
    let huge = "A".repeat(512 * 1024);
    let req = DispatchTurnRequest {
        attempt_id: "att-large".into(),
        conversation_id: "conv-large".into(),
        provider_instance_id: "pi-large".into(),
        account: ProfileAccountConfig::for_driver(ProviderDriver::Claude),
        cwd: dir.path().to_path_buf(),
        approval_policy: ApprovalPolicy::Never,
        model: None,
        effort: None,
        prompt: "hello".into(),
        attachments: vec![],
        launch_context: MaterializedLaunchContext {
            developer_instructions: huge.clone(),
            ..Default::default()
        },
        resume_session: None,
        mcp_servers: vec![],
        options_json: String::new(),
        ephemeral: false,
    };
    let (tx, mut rx) = mpsc::unbounded_channel();
    let _handle = adapter.dispatch_turn(req, tx).unwrap();
    let mut completed = false;
    while let Ok(Some(evt)) = timeout(Duration::from_secs(5), rx.recv()).await {
        if let ProviderEvent::Completed { final_text } = evt {
            assert_eq!(final_text, "ok-large");
            completed = true;
            break;
        }
    }
    assert!(completed);
    assert_eq!(fs::read_to_string(&marker).unwrap(), huge.len().to_string());
}

#[tokio::test]
async fn claude_dispatch_handle_drop_exits_cleanly_in_active_and_cancelling_states() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("claude-drop");
    fs::write(
        &script,
        r#"#!/usr/bin/env python3
import json, sys, time
def send(**kw): print(json.dumps(kw), flush=True)
init = json.loads(input())
send(type="control_response", response=dict(subtype="success", request_id=init["request_id"], response={}))
_user = json.loads(input())
send(type="system", subtype="init", session_id="sid-drop")
time.sleep(30)
"#,
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let adapter = ClaudeAdapter::with_binary(&script);

    for cancel_first in [false, true] {
        let req = DispatchTurnRequest {
            attempt_id: "att-drop".into(),
            conversation_id: "conv-drop".into(),
            provider_instance_id: "pi-drop".into(),
            account: ProfileAccountConfig::for_driver(ProviderDriver::Claude),
            cwd: dir.path().to_path_buf(),
            approval_policy: ApprovalPolicy::Never,
            model: None,
            effort: None,
            prompt: "hello".into(),
            attachments: vec![],
            launch_context: Default::default(),
            resume_session: None,
            mcp_servers: vec![],
            options_json: String::new(),
            ephemeral: false,
        };
        let (tx, mut rx) = mpsc::unbounded_channel();
        let handle = adapter.dispatch_turn(req, tx).unwrap();
        let mut pid = 0u32;
        while let Ok(Some(evt)) = timeout(Duration::from_secs(5), rx.recv()).await {
            match evt {
                ProviderEvent::ProcessStarted { process_pid, .. } => pid = process_pid,
                ProviderEvent::Acknowledged { .. } => break,
                _ => {}
            }
        }
        assert_ne!(pid, 0);
        if cancel_first {
            handle.cancel().unwrap();
        }
        drop(handle);

        let terminal = timeout(Duration::from_secs(5), async {
            loop {
                match rx.recv().await {
                    Some(
                        evt @ (ProviderEvent::Cancelled
                        | ProviderEvent::Failed { .. }
                        | ProviderEvent::StopUnconfirmed { .. }),
                    ) => break evt,
                    Some(_) => continue,
                    None => panic!("channel closed without terminal event"),
                }
            }
        })
        .await
        .expect("dropping handle must terminate Claude turn without spinning");
        assert!(
            matches!(terminal, ProviderEvent::Cancelled),
            "got {terminal:?}"
        );
    }
}

#[tokio::test]
async fn persistent_session_handle_drop_stops_claude_and_antigravity_without_spinning() {
    // 1. Claude persistent session drop in idle state
    let dir = tempfile::tempdir().unwrap();
    let (handle, mut rx) = launch(dir.path(), "import time\ntime.sleep(30)").await;
    drop(handle);
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);

    // 2. Antigravity persistent session drop in idle state
    let repo_dir = dir.path().join("repo");
    fs::create_dir_all(&repo_dir).unwrap();
    let agy_home = dir.path().join("agy-home");
    fs::create_dir_all(agy_home.join(".gemini/antigravity-cli")).unwrap();
    let adapter = mock_antigravity(dir.path(), "");
    let mut req = start(&repo_dir, ProviderDriver::Antigravity);
    req.account.home_dir = Some(agy_home);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter.start_session(req, tx).unwrap();
    handle.send_turn(turn("first")).unwrap();
    loop {
        if matches!(next(&mut rx).await, ProviderEvent::TurnCompleted { .. }) {
            break;
        }
    }
    drop(handle);
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
}

#[tokio::test]
async fn antigravity_uses_system_prompt_append_and_keeps_user_prompt_last() {
    for advertise_append in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let repo_dir = dir.path().join("repo");
        fs::create_dir_all(&repo_dir).unwrap();
        let agy_home = dir.path().join("agy-home");
        fs::create_dir_all(agy_home.join(".gemini/antigravity-cli")).unwrap();
        let script = dir.path().join("agy");
        let caps = if advertise_append {
            r#"{"loadSession": True, "sessionCapabilities": {"close": {}}, "_meta": {"antigravity": {"systemPrompt": {"append": True}}}}"#
        } else {
            r#"{"loadSession": True, "sessionCapabilities": {"close": {}}}"#
        };
        let expect_append = if advertise_append { "True" } else { "False" };
        fs::write(
            &script,
            format!(
                r###"#!/usr/bin/env python3
import json, sys
def send(obj):
    sys.stdout.write(json.dumps(obj) + "\n")
    sys.stdout.flush()
def read():
    line = sys.stdin.readline()
    return json.loads(line) if line else None
expect_append = {expect_append}
while True:
    msg = read()
    if msg is None:
        break
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"protocolVersion": 1, "agentCapabilities": {caps}}}}})
    elif method == "session/new":
        meta_append = (((params.get("_meta") or {{}}).get("antigravity") or {{}}).get("systemPrompt") or {{}}).get("append")
        if expect_append:
            assert meta_append == "## Workspace Repository Index\nrepo-a", meta_append
        else:
            assert meta_append is None, meta_append
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"sessionId": "agy-sp", "configOptions": [{{"category": "mode", "id": "mode", "currentValue": "auto", "options": [{{"value": "auto", "name": "Auto"}}]}}]}}}})
    elif method == "session/set_config_option":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method == "session/prompt":
        prompt = params["prompt"][0]["text"]
        assert prompt.endswith("scope-first\n\nFix auto-generated title"), prompt
        if expect_append:
            assert "Workspace Repository Index" not in prompt, prompt
        else:
            assert prompt.startswith("## Workspace Repository Index\nrepo-a"), prompt
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"stopReason": "end_turn"}}}})
    elif method == "session/close":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
        break
"###
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let data_root = dir.path().join("data");
        fs::create_dir_all(&data_root).unwrap();
        let adapter = AntigravityAdapter::with_binary(data_root, script);

        let mut req = start(&repo_dir, ProviderDriver::Antigravity);
        req.account.home_dir = Some(agy_home);
        req.launch_context.developer_instructions = "## Workspace Repository Index\nrepo-a".into();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let handle = adapter.start_session(req, tx).unwrap();
        handle
            .send_turn(SendTurnRequest {
                request_id: "req-1".into(),
                prompt: "Fix auto-generated title".into(),
                turn_scope_refresh_md: Some("scope-first".into()),
                ..Default::default()
            })
            .unwrap();
        assert!(matches!(
            next(&mut rx).await,
            ProviderEvent::Acknowledged { .. }
        ));
        assert!(matches!(
            next(&mut rx).await,
            ProviderEvent::TurnCompleted { .. }
        ));
        handle.shutdown(false).unwrap();
        assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
    }
}

#[tokio::test]
async fn antigravity_and_opencode_resumed_sessions_keep_stable_mcp_names_and_skip_developer_instructions()
 {
    let dir = tempfile::tempdir().unwrap();
    let repo_dir = dir.path().join("repo");
    fs::create_dir_all(&repo_dir).unwrap();
    let data_root = dir.path().join("data");
    fs::create_dir_all(&data_root).unwrap();

    // The host may persist a symlinked path while the adapter launches in the real cwd.
    let alias = dir.path().join("alias");
    std::os::unix::fs::symlink(dir.path(), &alias).unwrap();

    let bridge_bin = dir.path().join("mcp-bridge");
    fs::write(&bridge_bin, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&bridge_bin, fs::Permissions::from_mode(0o755)).unwrap();

    let log_file = dir.path().join("acp-events.jsonl");
    let script = dir.path().join("mock-acp");
    fs::write(
        &script,
        format!(
            r###"#!/usr/bin/env python3
import json, sys

LOG_PATH = {log_path:?}

def send(obj):
    print(json.dumps(obj), flush=True)

def log(entry):
    with open(LOG_PATH, "a") as f:
        f.write(json.dumps(entry) + "\n")

for line in sys.stdin:
    msg = json.loads(line)
    mid = msg.get("id")
    method = msg.get("method")
    params = msg.get("params") or {{}}
    if method == "initialize":
        send({{
            "jsonrpc": "2.0",
            "id": mid,
            "result": {{
                "protocolVersion": 1,
                "agentCapabilities": {{
                    "loadSession": True,
                    "sessionCapabilities": {{"close": {{}}}},
                }},
            }},
        }})
    elif method == "session/new":
        log({{"method": method, "mcp_names": [s["name"] for s in params.get("mcpServers", [])]}})
        send({{
            "jsonrpc": "2.0",
            "id": mid,
            "result": {{
                "sessionId": "acp-sess-1",
                "configOptions": [{{"category": "mode", "id": "mode", "currentValue": "auto", "options": [{{"value": "auto", "name": "Auto"}}]}}],
            }},
        }})
    elif method == "session/load":
        log({{"method": method, "mcp_names": [s["name"] for s in params.get("mcpServers", [])]}})
        send({{
            "jsonrpc": "2.0",
            "id": mid,
            "result": {{
                "configOptions": [{{"category": "mode", "id": "mode", "currentValue": "auto", "options": [{{"value": "auto", "name": "Auto"}}]}}],
            }},
        }})
    elif method == "session/set_config_option":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
    elif method == "session/prompt":
        assert len(line.encode()) <= 4*1024*1024
        if "First turn" in params["prompt"][0]["text"]:
            assert len(params["prompt"]) == 4
            assert all(p["type"] == "image" and p["mimeType"] == "image/jpeg" and p["data"].startswith("/9j/") for p in params["prompt"][1:])
        else:
            assert len(params["prompt"]) == 1
        log({{"method": method, "prompt": params["prompt"][0]["text"].replace("x"*4000000,"")}})
        send({{"jsonrpc": "2.0", "id": mid, "result": {{"stopReason": "end_turn"}}}})
    elif method == "session/close":
        send({{"jsonrpc": "2.0", "id": mid, "result": {{}}}})
        break
"###,
            log_path = log_file.to_string_lossy()
        ),
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();

    let mut mcp = McpServerSpec::stdio("devcroft", bridge_bin.to_string_lossy(), vec![]);
    mcp.trusted_tools = vec!["list_tasks".into()];

    for driver in [ProviderDriver::Antigravity, ProviderDriver::OpenCode] {
        let _ = fs::remove_file(&log_file);
        let home = alias
            .join("data/profiles/personal/instance")
            .join(driver.as_str());
        fs::create_dir_all(&home).unwrap();
        if driver == ProviderDriver::Antigravity {
            fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
        }

        let make_req = |conv_id: &str, resume: Option<NativeSessionRecord>| {
            let mut req = start(&repo_dir, driver);
            req.conversation_id = conv_id.to_owned();
            req.account.home_dir = Some(home.canonicalize().unwrap());
            req.account.managed_home = Some(home.clone());
            req.mcp_servers = vec![mcp.clone()];
            req.launch_context.developer_instructions =
                "## Static System Instructions\nNever repeat on resume.".into();
            req.launch_context.session_fallback_scope = Some("full initial scope".into());
            req.launch_context.conversation_handoff = Some("earlier goal".into());
            req.resume_session = resume;
            req
        };

        let run_once = |req: StartSessionRequest, turn_req: SendTurnRequest| {
            let data_root = data_root.clone();
            let script = script.clone();
            let expect_fresh = req.resume_session.is_none();
            async move {
                let (tx, mut rx) = mpsc::unbounded_channel();
                let handle = match driver {
                    ProviderDriver::Antigravity => {
                        AntigravityAdapter::with_binary(data_root, script)
                            .start_session(req, tx)
                            .unwrap()
                    }
                    ProviderDriver::OpenCode => OpenCodeAdapter::with_binary(data_root, script)
                        .start_session(req, tx)
                        .unwrap(),
                    _ => unreachable!(),
                };
                handle.send_turn(turn_req).unwrap();
                let native_ref = match next(&mut rx).await {
                    ProviderEvent::Acknowledged {
                        native_conversation_id,
                        fresh_session,
                        ..
                    } => {
                        assert_eq!(fresh_session, expect_fresh);
                        native_conversation_id
                    }
                    other => panic!("expected Acknowledged, got {other:?}"),
                };
                assert!(matches!(
                    next(&mut rx).await,
                    ProviderEvent::TurnCompleted { .. }
                ));
                handle.shutdown(false).unwrap();
                assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
                native_ref
            }
        };

        // Turn 1: fresh session -> includes developer_instructions + initial scope.
        let native_ref = run_once(
            make_req("conv-stable", None),
            SendTurnRequest {
                request_id: "r1".into(),
                prompt: format!("First turn{}", "x".repeat(4_000_000)),
                attachments: noisy_images(),
                turn_scope_refresh_md: Some("initial-scope".into()),
                ..Default::default()
            },
        )
        .await;

        // Turn 2: resumed session with unchanged scope (None) -> same MCP server name,
        // no duplicated developer_instructions.
        let resume = NativeSessionRecord {
            native_session_id: "ns-1".into(),
            conversation_id: "conv-stable".into(),
            provider_instance_id: "instance".into(),
            cwd: alias.join("repo"),
            native_ref,
            coverage_item_seq: 1,
        };
        let _ = run_once(
            make_req("conv-stable", Some(resume)),
            SendTurnRequest {
                request_id: "r2".into(),
                prompt: "Second turn".into(),
                turn_scope_refresh_md: None,
                ..Default::default()
            },
        )
        .await;

        // Turn 3: different conversation -> distinct deterministic MCP server suffix.
        let _ = run_once(
            make_req("conv-other", None),
            SendTurnRequest {
                request_id: "r3".into(),
                prompt: "Other conv".into(),
                turn_scope_refresh_md: None,
                ..Default::default()
            },
        )
        .await;

        let events: Vec<serde_json::Value> = fs::read_to_string(&log_file)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            events.len(),
            6,
            "expected 3 setup + 3 prompt events for {driver:?}"
        );
        assert_eq!(events[0]["method"], "session/new");
        assert_eq!(events[2]["method"], "session/load");
        let first = events[1]["prompt"].as_str().unwrap();
        assert_eq!(first.matches("earlier goal").count(), 1);
        assert_eq!(first.matches("full initial scope").count(), 1);
        assert!(!first.contains("initial-scope"));
        assert_eq!(
            events[0]["mcp_names"], events[2]["mcp_names"],
            "{driver:?} MCP server names must stay identical across process restarts for the same conversation"
        );
        assert_ne!(
            events[0]["mcp_names"], events[4]["mcp_names"],
            "{driver:?} MCP server names must differ across distinct conversations"
        );
        assert!(
            events[1]["prompt"]
                .as_str()
                .unwrap()
                .contains("Static System Instructions"),
            "{driver:?} fresh turn should include developer instructions"
        );
        assert_eq!(
            events[3]["prompt"].as_str().unwrap(),
            "Second turn",
            "{driver:?} resumed turn with unchanged scope must not re-append developer instructions"
        );
    }
}

fn noisy_images() -> Vec<PromptAttachment> {
    let mut pixels = image::RgbaImage::new(192, 192);
    let mut state = 123456789u32;
    for byte in pixels.as_mut() {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *byte = state as u8;
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    pixels.write_to(&mut buf, image::ImageFormat::Png).unwrap();
    assert!(buf.get_ref().len() > 140_000);
    vec![
        PromptAttachment::new(
            "gone.png".into(),
            "noise.png".into(),
            "image/png".into(),
            buf.into_inner()
        );
        3
    ]
}

fn noisy_large_image() -> (Vec<u8>, Vec<PromptAttachment>) {
    // 2200x1100 high-entropy RGB PNG (~7.3 MiB: >4 MiB frame limit, <=12 MiB media limit,
    // and width 2200 > 2048) forces actual geometric downscaling and JPEG encoding.
    let mut pixels = image::RgbImage::new(2200, 1100);
    let mut state = 123456789u32;
    for byte in pixels.as_mut() {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        *byte = state as u8;
    }
    let mut buf = std::io::Cursor::new(Vec::new());
    pixels.write_to(&mut buf, image::ImageFormat::Png).unwrap();
    let original = buf.into_inner();
    assert!(
        original.len() > 4 * 1024 * 1024 && original.len() <= image_codec::MAX_MEDIA_IMAGE_BYTES,
        "high-entropy 2200x1100 PNG should be 4..=12 MiB ({})",
        original.len()
    );
    let att = PromptAttachment::new(
        "gone.png".into(),
        "large-noise.png".into(),
        "image/png".into(),
        original.clone(),
    );
    (original, vec![att])
}

#[tokio::test]
async fn resident_claude_preserves_compact_defers_scope_and_sends_bounded_jpeg_frames() {
    let dir = tempfile::tempdir().unwrap();
    let (original_bytes, attachments) = noisy_large_image();
    let (handle, mut rx) = launch(
        dir.path(),
        r#"
import base64, struct
def jpeg_dims(raw):
    i = 2
    while i < len(raw):
        assert raw[i] == 0xff
        marker = raw[i + 1]
        i += 2
        if marker in (0xc0, 0xc1, 0xc2):
            h, w = struct.unpack(">HH", raw[i+3:i+7])
            return w, h
        seg = struct.unpack(">H", raw[i:i+2])[0]
        i += seg
    raise AssertionError("no SOF marker")

x=read()
assert x["message"]["content"]=="/compact"
replay(x)
result("compacted")
line=input()
assert len(line.encode())<4*1024*1024
x=json.loads(line)
blocks=x["message"]["content"]
assert len(blocks)==2 and "scope-changed" in blocks[0]["text"]
b=blocks[1]
assert b["type"]=="image" and b["source"]["media_type"]=="image/jpeg"
assert b["source"]["data"].startswith("/9j/")
raw=base64.b64decode(b["source"]["data"])
w, h = jpeg_dims(raw)
assert w < 2200 and h < 1100 and max(w, h) <= 2048, (w, h)
replay(x)
result("inspected")
x=read()
assert x["message"]["content"]=="follow up"
replay(x)
result("done")
sys.stdin.read()
"#,
    )
    .await;
    for (request, answer) in [
        (
            SendTurnRequest {
                prompt: "/compact".into(),
                ..turn("changed")
            },
            "compacted",
        ),
        (
            SendTurnRequest {
                prompt: "inspect the large screenshot".into(),
                attachments: attachments.clone(),
                turn_scope_refresh_md: None,
                ..turn("ordinary")
            },
            "inspected",
        ),
        (
            SendTurnRequest {
                prompt: "follow up".into(),
                turn_scope_refresh_md: None,
                ..turn("next")
            },
            "done",
        ),
    ] {
        handle.send_turn(request).unwrap();
        let event = next(&mut rx).await;
        assert!(
            matches!(event, ProviderEvent::Acknowledged { .. }),
            "{event:?}"
        );
        assert_eq!(
            next(&mut rx).await,
            ProviderEvent::TurnCompleted {
                final_text: answer.into()
            }
        );
    }
    // Original attachment bytes remain untouched after transport downscaling.
    assert_eq!(attachments[0].bytes(), original_bytes.as_slice());
    handle.shutdown(false).unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
}

#[tokio::test]
async fn resident_claude_rejects_fresh_compact_and_limits_task_patch_fields() {
    let dir = tempfile::tempdir().unwrap();
    let adapter = mock(
        dir.path(),
        r#"
send(type="system",subtype="task_progress",task_id="bg",patch=dict(description="use content_base64",raw=dict(data="SECRET"),extra="SECRET"))
x=read()
assert x["message"]["content"]=="/compact"
replay(x)
result("compacted")
sys.stdin.read()
"#,
    );

    // 1. Fresh resident session without resume_session rejects initial /compact so
    // historical handoff can never be silently skipped across host restarts.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut fresh = start(dir.path(), ProviderDriver::Claude);
    fresh.launch_context.conversation_handoff = Some("historical handoff".into());
    let fresh_handle = adapter.start_session(fresh, tx).unwrap();
    fresh_handle
        .send_turn(SendTurnRequest {
            prompt: "/compact".into(),
            ..turn("first")
        })
        .unwrap();
    let failed = next(&mut rx).await;
    assert!(
        matches!(&failed, ProviderEvent::TurnFailed { message } if message.contains("No resumable Claude session to compact")),
        "expected fresh /compact rejection, got {failed:?}"
    );

    // 2. After an initial turn establishes a session, task_progress strips unknown
    // payload fields and /compact is delivered literally.
    let (tx, mut rx) = mpsc::unbounded_channel();
    let handle = adapter
        .start_session(start(dir.path(), ProviderDriver::Claude), tx)
        .unwrap();
    handle.send_turn(turn("first")).unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged { .. }
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::BackgroundTaskStarted { .. }
    ));
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted { .. }
    ));
    assert!(
        matches!(next(&mut rx).await, ProviderEvent::BackgroundTaskUpdated { detail, .. } if detail == "use content_base64")
    );
    handle
        .send_turn(SendTurnRequest {
            prompt: "/compact".into(),
            ..turn("second")
        })
        .unwrap();
    assert!(matches!(
        next(&mut rx).await,
        ProviderEvent::Acknowledged { .. }
    ));
    assert_eq!(
        next(&mut rx).await,
        ProviderEvent::TurnCompleted {
            final_text: "compacted".into()
        }
    );
    handle.shutdown(false).unwrap();
    assert_eq!(next(&mut rx).await, ProviderEvent::SessionClosed);
}
