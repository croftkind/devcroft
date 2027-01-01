//! Durable source evidence and the smaller, unprivileged first-turn rendering.
use super::*;
use devcroft_agent_runtime::context::frame_history;

const STATE_LIMIT: usize = 32 * 1024;
const FRAME_LIMIT: usize = 24 * 1024;
const CUT: &str = " …[clipped]… ";
const STALE: &str = "Git working tree was not refreshed during resume fallback. Inspect the repository directly before relying on its current state.";

pub(super) fn clip(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.into();
    }
    let half = limit.saturating_sub(CUT.len()) / 2;
    format!(
        "{}{CUT}{}",
        &s[..s.floor_char_boundary(half)],
        &s[s.ceil_char_boundary(s.len() - half)..]
    )
}

#[derive(Serialize, Deserialize, Default)]
struct Excerpt {
    item_id: String,
    seq: i64,
    role: String,
    text: String,
}

#[derive(Serialize, Deserialize, Default)]
pub(super) struct State {
    version: u8,
    conversation_id: String,
    previous_checkpoint_id: Option<String>,
    covered_seq: i64,
    goal: Option<Excerpt>,
    user_turns: Vec<Excerpt>,
    dialogue: Vec<Excerpt>,
    attempts: Vec<String>,
    blockers: BTreeMap<String, String>,
    references: Vec<String>,
    omissions: BTreeMap<String, usize>,
}

#[derive(Default)]
pub(super) struct Prepared {
    pub state: State,
    pub interpretation: Option<String>,
    pub model: Option<String>,
    pub repos: Vec<SessionRepoRow>,
    pub changes: Vec<(String, String, String, String)>,
    legacy: Option<String>,
    fallback: bool,
}

impl State {
    fn bound(&mut self) {
        // Account for escaping once per entry. Leave room for the omission counters.
        let mut bytes = serde_json::to_vec(self).unwrap().len();
        if bytes <= STATE_LIMIT {
            return;
        }
        fn trim<T: Serialize>(v: &mut Vec<T>, keep: usize, bytes: &mut usize) -> usize {
            let mut count = 0;
            for entry in v.iter().take(v.len().saturating_sub(keep)) {
                if *bytes <= STATE_LIMIT - 256 {
                    break;
                }
                *bytes -= serde_json::to_vec(entry).unwrap().len();
                count += 1;
            }
            v.drain(..count);
            count
        }
        for (category, count) in [
            ("dialogue", trim(&mut self.dialogue, 0, &mut bytes)),
            ("verification", trim(&mut self.attempts, 0, &mut bytes)),
            ("references", trim(&mut self.references, 0, &mut bytes)),
            ("user turns", trim(&mut self.user_turns, 1, &mut bytes)),
        ] {
            if count > 0 {
                *self.omissions.entry(category.into()).or_default() += count
            }
        }
        while serde_json::to_vec(self).unwrap().len() > STATE_LIMIT {
            if self.blockers.pop_first().is_none() {
                break;
            }
            *self.omissions.entry("blockers".into()).or_default() += 1;
        }
    }
}

pub(super) fn authorized_text(db: &Connection, id: &str, text: &str) -> Result<String, HostError> {
    use crate::content::media::{MAX_REFERENCES, authorized_records, references};
    let ids = references(text)
        .take(MAX_REFERENCES + 1)
        .collect::<Vec<_>>();
    if ids.is_empty() {
        return Ok(text.into());
    }
    if ids.len() > MAX_REFERENCES {
        return Ok("[excess media references omitted]".into());
    }
    let allowed = authorized_records(db, id, &ids)?;
    let mut result = text.to_owned();
    for key in ids {
        if !allowed.iter().any(|r| r.media_id == key) {
            result = result.replace(key, "[unavailable]")
        }
    }
    Ok(result)
}

// Use the same predicate for delegation and recovery. Legacy messages may predate work_requests.
pub(super) const ELIGIBLE:&str = "
 FROM timeline_items ti LEFT JOIN work_requests wr
 ON wr.request_id=json_extract(ti.metadata_json,'$.request_id') AND wr.conversation_id=ti.conversation_id
 WHERE ti.conversation_id=?1 AND ti.kind IN ('message','assistant_message')
 AND ti.role IN ('user','assistant')
 AND coalesce(json_extract(ti.metadata_json,'$.request_id'),'') IS NOT ?2
 AND (wr.request_id IS NULL OR (wr.status NOT IN ('queued','running','uncertain') AND NOT wr.cancelled_while_queued))
 AND (ti.role='assistant' OR (coalesce(wr.source_kind,'user') IN ('user','parent_delegation')
 AND trim(ti.content) <> '/compact' AND coalesce(trim(wr.prompt),'') <> '/compact'))";

fn tool_fact(step: &Value, observed: bool, attempt: &str) -> Option<String> {
    if step["type"] != "tool_call" {
        return None;
    }
    let kind = match step["kind"].as_str()? {
        k @ ("shell" | "read" | "edit" | "search" | "mcp" | "web" | "subagent" | "other") => k,
        _ => return None,
    };
    let status = step["status"]
        .as_str()
        .filter(|s| matches!(*s, "completed" | "failed" | "cancelled"))
        .unwrap_or("unknown");
    let id = step["tool_call_id"]
        .as_str()
        .filter(|id| {
            id.len() <= 128
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b))
        })
        .unwrap_or("unknown");
    let code = step["exit_code"]
        .as_i64()
        .filter(|_| observed && kind == "shell")
        .map(|c| format!(", observed exit {c}"))
        .unwrap_or_default();
    Some(format!(
        "[tool {attempt}/{id}] {kind} {status} (provider-reported){code}"
    ))
}

pub(super) fn prepare(
    db: &Connection,
    id: &str,
    current: &str,
    fallback: bool,
) -> Result<Option<Prepared>, HostError> {
    let (kind, session): (String, Option<String>) = db.query_row(
        "SELECT kind,session_id FROM conversations WHERE conversation_id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    if kind == "session_review" {
        return Ok(None);
    }
    let mut out = Prepared {
        fallback,
        ..Default::default()
    };
    let prior=db.query_row("SELECT item_id,metadata_json FROM timeline_items WHERE conversation_id=?1 AND kind='context_checkpoint' ORDER BY item_seq DESC LIMIT 1",[id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
    if let Some((item, raw)) = prior {
        let mut meta: Value = serde_json::from_str(&raw).unwrap_or_default();
        if let Ok(state) = serde_json::from_value::<State>(meta["handoff_state"].take())
            && state.version == 1
            && state.conversation_id == id
        {
            out.state = state;
            out.interpretation = meta["interpretation"].as_str().map(str::to_owned);
            out.model = meta["model"].as_str().map(str::to_owned);
        } else if let Some(saved) = meta["handoff"].as_str() {
            // Legacy Markdown has no provenance for quoted anchors or grants.
            let readable = saved
                .split("## Recent images")
                .next()
                .unwrap_or_default()
                .split("## Linked work")
                .next()
                .unwrap_or_default();
            if ![
                "med-",
                "art-",
                "anchors_json",
                "file_attachment",
                "devcroft:",
            ]
            .iter()
            .any(|token| readable.contains(token))
            {
                out.legacy = Some(clip(readable, 2048));
            }
        }
        out.state.previous_checkpoint_id = Some(item);
    }
    let state = &mut out.state;
    state.version = 1;
    state.conversation_id = id.into();
    let boundary = state.covered_seq;
    for e in state
        .goal
        .iter_mut()
        .chain(&mut state.user_turns)
        .chain(&mut state.dialogue)
    {
        e.text = authorized_text(db, id, &e.text)?;
    }
    // Mutable records are reloaded from SQLite, so their omissions are recomputed too.
    state
        .omissions
        .retain(|k, _| matches!(k.as_str(), "dialogue" | "user turns"));
    for role in ["user", "assistant"] {
        let sql = format!(
            "SELECT ti.item_id,ti.item_seq,ti.content,ti.attempt_id,json_extract(ti.metadata_json,'$.steps'),json_extract(ti.metadata_json,'$.observed_exit_codes') {ELIGIBLE} AND ti.item_seq>?3 AND ti.role=?4 ORDER BY ti.item_seq"
        );
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query(params![
            id,
            Some(current).filter(|s| !s.is_empty()),
            boundary,
            role
        ])?;
        while let Some(row) = rows.next()? {
            let text = row.get::<_, String>(2)?;
            let e = Excerpt {
                item_id: row.get(0)?,
                seq: row.get(1)?,
                role: role.into(),
                text: authorized_text(db, id, &clip(&text, 2560))?,
            };
            state.covered_seq = state.covered_seq.max(e.seq);
            if role == "user" {
                if state.goal.is_none() {
                    state.goal = Some(e)
                } else {
                    state.user_turns.push(e)
                }
            } else {
                if !e.text.is_empty() {
                    state.dialogue.push(e)
                }
                if let Some(raw) = row.get::<_, Option<String>>(4)? {
                    let attempt = row.get::<_, Option<String>>(3)?.unwrap_or_default();
                    let observed = row.get::<_, Option<bool>>(5)?.unwrap_or_default();
                    for step in serde_json::from_str::<Vec<Value>>(&raw).unwrap_or_default() {
                        if let Some(fact) = tool_fact(&step, observed, &attempt) {
                            state.attempts.push(fact)
                        }
                    }
                }
            }
        }
    }
    // Refresh mutable statuses by their identity, including cancellation with no assistant text.
    state.attempts.retain(|s| s.starts_with("[tool "));
    state.blockers.clear();
    state.references.clear();
    let mut stmt=db.prepare("SELECT a.attempt_id,a.status,cp.workspace_repo_id,cp.before_oid,cp.after_oid
        FROM work_requests w JOIN attempts a USING(request_id)
        LEFT JOIN attempt_checkpoints cp ON cp.attempt_id=a.attempt_id AND cp.after_oid IS NOT NULL AND cp.before_oid<>cp.after_oid
        WHERE w.conversation_id=?1 AND w.request_id<>?2 AND w.status NOT IN ('queued','running','uncertain')
        AND NOT w.cancelled_while_queued AND trim(w.prompt)<>'/compact' ORDER BY a.rowid,cp.workspace_repo_id")?;
    let mut rows = stmt.query(params![id, current])?;
    while let Some(row) = rows.next()? {
        let attempt: String = row.get(0)?;
        let status: String = row.get(1)?;
        let mut fact = format!("[attempt {attempt}] {status}");
        if let Some(repo) = row.get::<_, Option<String>>(2)? {
            let before: String = row.get(3)?;
            let after: String = row.get(4)?;
            fact.push_str(&format!(
                " repository {repo} changed (historical {before}..{after})"
            ));
            out.changes.push((repo, attempt.clone(), before, after));
        }
        if status != "completed" {
            state.blockers.insert(attempt, fact);
        } else {
            state.attempts.push(fact)
        }
    }
    let mut cards=db.prepare("SELECT item_id,kind,content,metadata_json FROM timeline_items WHERE conversation_id=?1
        AND kind IN ('child_completed','child_failed','child_cancelled','review_completed','review_failed') ORDER BY item_seq")?;
    let mut rows = cards.query([id])?;
    while let Some(row) = rows.next()? {
        let meta: Value = serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default();
        let key = meta["delegation_id"]
            .as_str()
            .or(meta["review_attempt_id"].as_str())
            .map(str::to_owned)
            .unwrap_or(row.get(0)?);
        let kind: String = row.get(1)?;
        let detail = clip(&row.get::<_, String>(2)?, 1536);
        let fact = format!("[{kind} {key}] {detail}");
        if kind.ends_with("completed") {
            state.attempts.push(fact)
        } else {
            state.blockers.insert(key, fact);
        }
    }
    let mut blocked=db.prepare("SELECT delegation_id,result_summary FROM delegations WHERE parent_conversation_id=?1 AND status='blocked'")?;
    for row in blocked.query_map([id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (key, text) = row?;
        state.blockers.insert(
            key.clone(),
            format!("[child {key} blocked] {}", clip(&text, 1536)),
        );
    }
    // Re-resolve exact references even for evidence older than the checkpoint.
    let mut anchors=db.prepare(&format!("SELECT ti.item_id,ti.anchors_json {ELIGIBLE} AND ti.anchors_json<>'[]' ORDER BY ti.item_seq"))?;
    let mut rows = anchors.query(params![id, Some(current).filter(|s| !s.is_empty())])?;
    while let Some(row) = rows.next()? {
        let source: String = row.get(0)?;
        for anchor in parse_message_anchors(&row.get::<_, String>(1)?).unwrap_or_default() {
            let reference=match anchor {
                MessageAnchor::Artifact{artifact_id,rev,selection} if db.query_row("SELECT EXISTS(SELECT 1 FROM artifact_revisions WHERE artifact_id=?1 AND rev=?2)",params![artifact_id,rev],|r|r.get::<_,bool>(0))? =>
                    format!("artifact {artifact_id} revision {rev} {}",json!(selection)),
                MessageAnchor::PrDiff{pull_request_id,head_oid,file_path,line_start,line_end,side,..} if db.query_row("SELECT EXISTS(SELECT 1 FROM pull_requests WHERE pull_request_id=?1)",[&pull_request_id],|r|r.get::<_,bool>(0))? =>
                    format!("PR {pull_request_id}@{head_oid} {file_path} {side} {line_start}-{line_end}"),
                _=>continue,
            };
            state.references.push(format!("[{source}] {reference}"));
        }
    }
    let media = warm::recent_media(db, id, current)?;
    if !media.is_empty() {
        state.references.push(media)
    }
    if state.goal.is_none()
        && state.dialogue.is_empty()
        && state.attempts.is_empty()
        && state.blockers.is_empty()
        && state.references.is_empty()
        && out.legacy.is_none()
    {
        return Ok(None);
    }
    if let Some(session) = session {
        out.repos = load_session_repos_conn(db, &session)?;
        let links = rollover::linked_state(db, &session)?;
        state.references.extend(links.lines().map(str::to_owned));
    }
    if current.is_empty() {
        state.covered_seq = db.query_row(
            "SELECT coalesce(max(item_seq),0) FROM timeline_items WHERE conversation_id=?1",
            [id],
            |r| r.get(0),
        )?;
    }
    state.bound();
    Ok(Some(out))
}

impl Prepared {
    pub fn transcript(&self) -> String {
        self.state
            .goal
            .iter()
            .chain(&self.state.user_turns)
            .chain(&self.state.dialogue)
            .map(|e| format!("[{} {} {}] {}", e.role, e.seq, e.item_id, e.text))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn git(
        &self,
        db: &WorkspaceDb,
        locks: &CheckoutIoLocks,
        ws: &str,
        held: &[SessionRepoRow],
    ) -> Result<String, HostError> {
        if self.fallback {
            return Ok(String::new());
        }
        let mut out = String::new();
        for repo in &self.repos {
            let id = &repo.workspace_repo_id;
            let capture = || -> Result<Option<String>, HostError> {
                let ready:bool=db.with_conn(|c|Ok(c.query_row("SELECT EXISTS(SELECT 1 FROM session_repos WHERE session_id=?1 AND workspace_repo_id=?2 AND checkout_phase='ready' AND write_lock_attempt_id IS NULL AND canonical_rel_path=?3)",params![repo.session_id,id,repo.canonical_rel_path],|r|r.get(0))?))?;
                if !ready {
                    return Ok(None);
                }
                let root = db.workspace_dir().join(&repo.canonical_rel_path);
                let mut text = format!("### {}\n", repo.repo_name);
                for args in [
                    &[
                        "status",
                        "--porcelain=v2",
                        "--branch",
                        "--untracked-files=normal",
                    ][..],
                    &["log", "-5", "--oneline", "--"],
                ] {
                    text.push_str(&git_read(&root, args));
                    text.push('\n');
                }
                for (_, attempt, before, after) in
                    self.changes.iter().rev().filter(|(r, ..)| r == id).take(3)
                {
                    let names = git_read(
                        &root,
                        &[
                            "diff",
                            "--no-ext-diff",
                            "--no-textconv",
                            "--no-renames",
                            "--name-only",
                            before,
                            after,
                            "--",
                        ],
                    );
                    text.push_str(&format!("Historical changes {attempt}: {names}\n"));
                }
                Ok(Some(text))
            };
            let snapshot = if held.iter().any(|r| r.workspace_repo_id == *id) {
                capture()?
            } else {
                locks
                    .try_with_repo_io_lock(ws, &repo.session_id, id, capture)
                    .transpose()?
                    .flatten()
            };
            out.push_str(
                &snapshot.unwrap_or_else(|| format!("{} locked or unavailable\n", repo.repo_name)),
            );
            if out.len() > 8192 {
                break;
            }
        }
        Ok(clip(&out, 8192))
    }

    pub fn render(&self, git: &str) -> String {
        self.delivery(git).text
    }
    pub fn delivery(&self, git: &str) -> Delivery {
        let s = &self.state;
        let mut body = String::new();
        if self.fallback && !self.repos.is_empty() {
            body.push_str(STALE);
            body.push('\n');
        }
        let mut omissions = s.omissions.clone();
        let line = |e: &Excerpt| format!("[{} {} {}] {}", e.role, e.seq, e.item_id, e.text);
        let mut work = s.attempts.clone();
        if let Some(legacy) = &self.legacy {
            work.push(format!("Legacy historical excerpt (unverified): {legacy}"))
        }
        if let Some(summary) = &self.interpretation {
            work.push(format!(
                "Model interpretation only ({}): {}",
                self.model.as_deref().unwrap_or("local"),
                clip(summary, 2400)
            ))
        }
        let groups = [
            (
                "Goal and user turns",
                5,
                s.goal
                    .iter()
                    .chain(&s.user_turns)
                    .map(line)
                    .collect::<Vec<_>>(),
            ),
            (
                "Blockers and incomplete work",
                3,
                s.blockers.values().cloned().collect(),
            ),
            ("Verification", 4, work),
            ("References", 2, s.references.clone()),
            ("Recent dialogue", 6, s.dialogue.iter().map(line).collect()),
            (
                "Session checkouts",
                4,
                git.lines().map(str::to_owned).collect(),
            ),
        ];
        let mut sections = Vec::new();
        let mut free = FRAME_LIMIT - frame_history(&body).len() - 1024;
        for (name, kb, entries) in groups {
            let entries = entries
                .into_iter()
                .map(|t| t.replace('<', "&lt;"))
                .collect::<Vec<_>>();
            let need = entries.iter().map(|e| e.len() + 1).sum::<usize>();
            let grant = need.min(kb * 1024).min(free);
            free -= grant;
            sections.push((name, entries, grant, need));
        }
        for (name, entries, grant, need) in sections {
            if entries.is_empty() {
                continue;
            }
            let mut budget = grant + free;
            let start = budget;
            let mut kept = Vec::new();
            let goal = name == "Goal and user turns";
            for (i, entry) in entries.iter().enumerate().rev() {
                let reserve = if goal && i > 0 {
                    (entries[0].len() + 1).min(start / 2)
                } else {
                    0
                };
                let available = budget.saturating_sub(reserve);
                if entry.len() < available {
                    budget -= entry.len() + 1;
                    kept.push(entry.clone());
                } else if available > 192 && (goal || name == "Recent dialogue") {
                    let t = clip(entry, available - 1);
                    budget -= t.len() + 1;
                    kept.push(t);
                } else {
                    *omissions.entry(name.into()).or_default() += 1;
                }
            }
            free = budget;
            if !kept.is_empty() {
                kept.reverse();
                body.push_str(&format!("\n## {name}\n{}\n", kept.join("\n")));
            }
            debug_assert!(need >= start - budget);
        }
        if !omissions.is_empty() {
            body.push_str(&format!("\nOmitted by byte budget: {}", json!(omissions)))
        }
        let result = frame_history(&body);
        assert!(result.len() <= FRAME_LIMIT);
        Delivery {
            text: result,
            model: self.model.clone(),
            omissions,
            captured_at_ms: (!git.is_empty()).then(now_ms),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Delivery {
    pub text: String,
    pub model: Option<String>,
    pub omissions: BTreeMap<String, usize>,
    pub captured_at_ms: Option<i64>,
}

// Bound the pipe itself. A large untracked directory must not become an unbounded allocation.
fn git_read(path: &Path, args: &[&str]) -> String {
    use std::{io::Read, process::Stdio};
    let run = || -> std::io::Result<String> {
        let mut child = crate::git::GitCmd::at(path)
            .command()
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut bytes = Vec::new();
        let result = child
            .stdout
            .take()
            .unwrap()
            .take(4097)
            .read_to_end(&mut bytes);
        let status = child.wait()?;
        result?;
        if bytes.len() > 4096 {
            return Ok(format!(
                "{} [clipped]",
                String::from_utf8_lossy(&bytes[..4096])
            ));
        }
        Ok(if status.success() {
            String::from_utf8_lossy(&bytes).into_owned()
        } else {
            "[unavailable]".into()
        })
    };
    run().unwrap_or_else(|_| "[unavailable]".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn five_rollovers_keep_ordered_corrections_and_open_failures() {
        let (_dir, db) = warm::tests::fixture();
        db.execute_batch("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,created_at_ms)
            VALUES ('failure','c',1,'system','child_failed','Missing fixture',1),('compact','c',2,'user','message','/compact',2)").unwrap();
        let mut seq = 2;
        for round in 1..=5 {
            for i in 0..44 {
                seq += 1;
                let (role, text) = match i {
                    0 => ("user", format!("correction-{round}")),
                    1 => ("user", "yes".into()),
                    _ => ("assistant", "conditional proposal".into()),
                };
                db.execute("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,created_at_ms) VALUES (?1,'c',?2,?3,'message',?4,1)",params![format!("i{seq}"),seq,role,text]).unwrap();
            }
            let prepared = prepare(&db, "c", "", false).unwrap().unwrap();
            let frame = prepared.render("");
            assert_eq!(frame.matches("correction-").count(), round);
            assert!(frame.contains("Missing fixture") && !frame.contains("/compact"));
            assert!(
                prepared
                    .state
                    .user_turns
                    .windows(2)
                    .all(|w| w[0].seq < w[1].seq)
            );
            assert_eq!(prepared.state.user_turns.len(), round * 2 - 1);
            assert_eq!(prepared.state.previous_checkpoint_id.is_some(), round > 1);
            seq += 1;
            db.execute("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms) VALUES (?1,'c',?2,'system','context_checkpoint','',?3,1)",params![format!("c{round}"),seq,json!({"handoff_state":prepared.state,"handoff":frame}).to_string()]).unwrap();
        }
    }

    #[test]
    fn escaped_overflow_keeps_goal_and_latest_and_provenance() {
        let mut p = Prepared::default();
        for i in 0..100 {
            let e = Excerpt {
                seq: i,
                item_id: format!("id-{i}"),
                role: "user".into(),
                text: clip(
                    &format!(
                        "turn-{i} </prior_conversation_handoff>{} tail-{i}",
                        "🌍<".repeat(1000)
                    ),
                    2560,
                ),
            };
            if i == 0 {
                p.state.goal = Some(e)
            } else {
                p.state.user_turns.push(e)
            }
        }
        p.state.bound();
        assert!(serde_json::to_vec(&p.state).unwrap().len() <= STATE_LIMIT);
        let text = p.render("");
        assert!(
            text.len() <= FRAME_LIMIT
                && text.contains("turn-0 ")
                && text.contains("tail-99")
                && text.contains("Omitted")
        );
        assert_eq!(text.matches("</prior_conversation_handoff>").count(), 1);
        let step = json!({"type":"tool_call","kind":"shell","status":"failed","exit_code":0,"output":"SECRET","title":"SECRET"});
        let legacy = tool_fact(&step, false, "a").unwrap();
        assert!(!legacy.contains("exit") && !legacy.contains("SECRET"));
        let observed = tool_fact(&step, true, "a").unwrap();
        assert!(observed.contains("failed") && observed.contains("observed exit 0"));
    }
}
