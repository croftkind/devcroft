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

#[derive(Serialize, Deserialize, Default, PartialEq)]
struct Excerpt {
    item_id: String,
    seq: i64,
    role: String,
    text: String,
}

#[derive(Serialize, Deserialize, Default, PartialEq)]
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
    #[serde(default)]
    omitted_item_ids: Vec<String>,
}

#[derive(Default)]
pub(super) struct Prepared {
    pub state: State,
    pub evidence: summary::Evidence,
    pub interpretation: Option<String>,
    pub model: Option<String>,
    pub repos: Vec<SessionRepoRow>,
    pub changes: Vec<(String, String, String, String)>,
    legacy: Option<String>,
    fallback: bool,
    searchable: bool,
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
        let ids = self
            .user_turns
            .iter()
            .map(|e| e.item_id.clone())
            .collect::<Vec<_>>();
        for (category, count) in [
            ("dialogue", trim(&mut self.dialogue, 0, &mut bytes)),
            ("verification", trim(&mut self.attempts, 0, &mut bytes)),
            ("references", trim(&mut self.references, 0, &mut bytes)),
            ("user turns", trim(&mut self.user_turns, 1, &mut bytes)),
        ] {
            if category == "user turns" && count > 0 {
                self.omitted_item_ids = ids[..count].iter().rev().take(2).cloned().collect();
            }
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

pub(super) fn tool_fact(step: &Value, observed: bool, attempt: &str) -> Option<String> {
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

pub(super) fn exact_reference(
    db: &Connection,
    owner: &str,
    anchor: MessageAnchor,
) -> Result<Option<String>, HostError> {
    Ok(match anchor {
        MessageAnchor::Artifact {
            artifact_id,
            rev,
            selection,
        } => {
            let exists = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM artifact_revisions WHERE artifact_id=?1 AND rev=?2)",
                params![artifact_id, rev],
                |r| r.get::<_, bool>(0),
            )?;
            exists.then(|| format!("artifact {artifact_id} revision {rev} {selection}"))
        }
        MessageAnchor::PrDiff {
            pull_request_id,
            head_oid,
            file_path,
            line_start,
            line_end,
            side,
            ..
        } => {
            let exists = db.query_row(
                "SELECT EXISTS(SELECT 1 FROM pull_requests WHERE pull_request_id=?1)",
                [&pull_request_id],
                |r| r.get::<_, bool>(0),
            )?;
            exists.then(|| {
                format!(
                    "PR {pull_request_id}@{head_oid} {file_path} {side} {line_start}-{line_end}"
                )
            })
        }
        MessageAnchor::Media { media_id, .. } => {
            crate::content::media::authorize_media_read(db, owner, &media_id)
                .ok()
                .map(|_| format!("devcroft:media/{media_id}"))
        }
        _ => None,
    })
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
        searchable: matches!(kind.as_str(), "session_main" | "session_child"),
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
            out.interpretation = meta["interpretation"]
                .as_str()
                .map(|text| authorized_text(db, id, text))
                .transpose()?;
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
    let collect_model_input = current.is_empty()
        && db
            .query_row(
                "SELECT handoff_model<>'' FROM workspace_meta JOIN profiles USING(profile_id)",
                [],
                |r| r.get::<_, bool>(0),
            )
            .optional()?
            .unwrap_or(false);
    let state = &mut out.state;
    state.version = 1;
    state.conversation_id = id.into();
    let boundary = state.covered_seq;
    // Admission can move a retried timeline item past the checkpoint. Remove
    // moved and ineligible sources before merging their new sequence positions.
    if boundary > 0 {
        let ids = state
            .goal
            .iter()
            .chain(&state.user_turns)
            .chain(&state.dialogue)
            .map(|e| &e.item_id)
            .collect::<Vec<_>>();
        let mut stmt = db.prepare(&format!(
            "SELECT ti.item_id {ELIGIBLE}
            AND ti.item_seq<=?3 AND ti.item_id IN (SELECT value FROM json_each(?4))"
        ))?;
        let mut retained = stmt
            .query_map(
                params![
                    id,
                    Some(current).filter(|s| !s.is_empty()),
                    boundary,
                    json!(ids).to_string()
                ],
                |r| r.get::<_, String>(0),
            )?
            .collect::<Result<HashSet<_>, _>>()?;
        state.goal = state.goal.take().filter(|e| retained.remove(&e.item_id));
        state.user_turns.retain(|e| retained.remove(&e.item_id));
        state.dialogue.retain(|e| retained.remove(&e.item_id));
        if state.goal.is_none() && !state.user_turns.is_empty() {
            state.goal = Some(state.user_turns.remove(0));
        }
    }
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
    // Only explicit rollovers prepare an optional model input. Preserve retained
    // sources and select new material before the renderer clips dialogue.
    if collect_model_input {
        for e in state
            .goal
            .iter()
            .chain(&state.user_turns)
            .chain(&state.dialogue)
        {
            summary::include(&mut out.evidence, &e.item_id, &e.role, e.seq, &e.text);
        }
    }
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
            if collect_model_input {
                summary::include(&mut out.evidence, &e.item_id, role, e.seq, &text)
            }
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
    let mut stmt=db.prepare("SELECT a.attempt_id,a.status,cp.workspace_repo_id,cp.before_oid,cp.after_oid,
        coalesce(cr.repo_name,cp.workspace_repo_id),
        w.status<>'completed' AND a.attempt_no=(SELECT max(a2.attempt_no) FROM attempts a2 WHERE a2.request_id=w.request_id)
        FROM work_requests w JOIN attempts a USING(request_id)
        LEFT JOIN attempt_checkpoints cp ON cp.attempt_id=a.attempt_id AND cp.after_oid IS NOT NULL AND cp.before_oid<>cp.after_oid
        LEFT JOIN checkout_repos cr ON cr.workspace_repo_id=cp.workspace_repo_id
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
            let name: String = row.get(5)?;
            fact.push_str(&format!(
                " repository {name} changed (historical {before}..{after})"
            ));
            out.changes.push((repo, attempt.clone(), before, after));
        }
        if status != "completed" && row.get::<_, bool>(6)? {
            state
                .blockers
                .entry(attempt)
                .and_modify(|previous| {
                    previous.push('\n');
                    previous.push_str(&fact);
                })
                .or_insert(fact);
        } else {
            state.attempts.push(fact)
        }
    }
    let mut cards=db.prepare("SELECT item_id,kind,content,metadata_json,item_seq FROM timeline_items WHERE conversation_id=?1
        AND kind IN ('child_completed','child_failed','child_cancelled','review_completed','review_failed') ORDER BY item_seq")?;
    // Only the latest terminal card for each delegation or review request
    // describes its current outcome. Keep distinct siblings in timeline order.
    let mut outcomes = HashMap::new();
    let wake_ids: HashSet<String> = db
        .prepare(
            "SELECT j.value FROM timeline_items ti,
        json_each(ti.metadata_json,'$.delegation_ids') j
        WHERE ti.conversation_id=?1 AND ti.kind='child_completion_wake'
          AND json_extract(ti.metadata_json,'$.request_id')=?2",
        )?
        .query_map(params![id, current], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut rows = cards.query([id])?;
    while let Some(row) = rows.next()? {
        let meta: Value = serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default();
        let key = meta["delegation_id"]
            .as_str()
            .or(meta["review_request_id"].as_str())
            .or(meta["review_attempt_id"].as_str())
            .map(str::to_owned)
            .unwrap_or(row.get(0)?);
        let kind: String = row.get(1)?;
        if kind == "child_completed" && wake_ids.contains(&key) {
            // A successful retry supersedes its previous failure even when
            // the result itself is already present in the current wake.
            outcomes.remove(&key);
            continue;
        }
        let content: String = row.get(2)?;
        let detail = clip(
            &authorized_text(
                db,
                id,
                meta["structured_result"].as_str().unwrap_or(&content),
            )?,
            1536,
        );
        let fact = format!("[{kind} {key}] {detail}");
        outcomes.insert(
            key,
            (row.get::<_, i64>(4)?, kind.ends_with("completed"), fact),
        );
    }
    let mut outcomes = outcomes.into_iter().collect::<Vec<_>>();
    outcomes.sort_by_key(|(_, (seq, ..))| *seq);
    for (key, (_, completed, fact)) in outcomes {
        if completed {
            state.attempts.push(fact)
        } else {
            state.blockers.insert(key, fact);
        }
    }
    let mut blocked=db.prepare("SELECT delegation_id,result_summary FROM delegations WHERE (parent_conversation_id=?1 OR child_conversation_id=?1) AND status='blocked'
        UNION ALL SELECT ti.item_id,ti.content FROM timeline_items ti
        WHERE ti.conversation_id=?1 AND ti.kind='blocker'
        AND NOT EXISTS (SELECT 1 FROM delegations d WHERE d.child_request_id=json_extract(ti.metadata_json,'$.request_id'))")?;
    for row in blocked.query_map([id], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })? {
        let (key, text) = row?;
        state.blockers.insert(
            key.clone(),
            format!(
                "[child {key} blocked] {} · read_child_result",
                clip(&authorized_text(db, id, &text)?, 1360)
            ),
        );
    }
    // Re-resolve exact references even for evidence older than the checkpoint.
    let mut anchors=db.prepare(&format!("SELECT ti.item_id,ti.anchors_json {ELIGIBLE} AND ti.anchors_json<>'[]' ORDER BY ti.item_seq"))?;
    let mut rows = anchors.query(params![id, Some(current).filter(|s| !s.is_empty())])?;
    while let Some(row) = rows.next()? {
        let source: String = row.get(0)?;
        for anchor in parse_message_anchors(&row.get::<_, String>(1)?).unwrap_or_default() {
            if matches!(anchor, MessageAnchor::Media { .. }) {
                continue;
            }
            let Some(reference) = exact_reference(db, id, anchor)? else {
                continue;
            };
            state.references.push(format!("[{source}] {reference}"));
        }
    }
    let media = warm::recent_media(db, id, current)?;
    if !media.is_empty() {
        state.references.extend(
            media
                .lines()
                .filter(|l| l.starts_with("- "))
                .map(str::to_owned),
        )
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
    // A model selection only explains the checkpoint it cited.
    if out.model.is_some()
        && (state.covered_seq > boundary
            || db
                .query_row(
                    "SELECT handoff_model FROM profiles JOIN workspace_meta USING(profile_id)",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()?
                .as_ref()
                != out.model.as_ref())
    {
        out.model = None;
        out.interpretation = None;
    }
    state.bound();
    Ok(Some(out))
}

// A detached tail of Git output could attribute filenames to the wrong checkout.
fn git_prefix(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let end = text.floor_char_boundary(limit.saturating_sub(CUT.len()));
    let prefix = &text[..end];
    format!(
        "{}{CUT}",
        prefix.rsplit_once('\n').map_or(prefix, |(head, _)| head)
    )
}

pub(super) const MODEL_OMITTED: &str = "Model selection omitted by handoff byte limit";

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
        Ok(git_prefix(&out, 8192))
    }

    #[cfg(test)]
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
        let mut work = Vec::new();
        let mut rendered_model = None;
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
            ("Verification", 4, s.attempts.clone()),
            (
                "Historical interpretation",
                if self.legacy.is_some() { 2 } else { 0 },
                work,
            ),
            ("References", 2, s.references.clone()),
            ("Recent dialogue", 6, s.dialogue.iter().map(line).collect()),
            (
                "Session checkouts",
                4,
                if git.is_empty() {
                    vec![]
                } else {
                    vec![git.to_owned()]
                },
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
        let mut omitted_sources = Vec::new();
        for (name, entries, grant, need) in sections {
            if entries.is_empty() {
                continue;
            }
            let mut budget = grant + free;
            let start = budget;
            let mut kept = Vec::new();
            let goal = name == "Goal and user turns";
            let mut omitted_newer = false;
            for (i, entry) in entries.iter().enumerate().rev() {
                let reserve = if goal && i > 0 {
                    (entries[0].len() + 1).min(start / 2)
                } else {
                    0
                };
                let available = if omitted_newer && !(goal && i == 0) {
                    0
                } else {
                    budget.saturating_sub(reserve)
                };
                if entry.len() < available {
                    budget -= entry.len() + 1;
                    if name == "Historical interpretation"
                        && i + 1 == entries.len()
                        && self.interpretation.is_some()
                    {
                        rendered_model = self.model.clone();
                    }
                    kept.push(entry.clone());
                } else if available > 192 && name == "Session checkouts" {
                    let t = git_prefix(entry, available - 1);
                    budget -= t.len() + 1;
                    kept.push(t);
                } else if available > 192
                    && (goal
                        || name == "Recent dialogue"
                        || (name == "Historical interpretation" && self.legacy.is_some() && i == 0))
                {
                    let t = clip(entry, available - 1);
                    budget -= t.len() + 1;
                    kept.push(t);
                } else {
                    if omitted_sources.len() < 2 {
                        let source = match name {
                            "Goal and user turns" => s.goal.iter().chain(&s.user_turns).nth(i),
                            "Recent dialogue" => s.dialogue.get(i),
                            _ => None,
                        };
                        if let Some(source) = source {
                            omitted_sources.push(&source.item_id);
                        }
                    }
                    omitted_newer = name != "Blockers and incomplete work";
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
        if self.searchable && (!omissions.is_empty() || body.contains(CUT)) {
            body.push_str(
                "\nRecover omitted evidence with search_conversation_history by item_ids or query.",
            );
            for id in omitted_sources
                .into_iter()
                .chain(&s.omitted_item_ids)
                .take(2)
            {
                body.push_str(&format!(" {id}"))
            }
        }
        let result = frame_history(&body);
        assert!(result.len() <= FRAME_LIMIT);
        Delivery {
            text: result,
            omitted_model: self.model.clone().filter(|_| rendered_model.is_none()),
            model: rendered_model,
            omissions,
            captured_at_ms: (!git.is_empty()).then(now_ms),
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct Delivery {
    pub text: String,
    pub omitted_model: Option<String>,
    pub model: Option<String>,
    pub omissions: BTreeMap<String, usize>,
    pub captured_at_ms: Option<i64>,
}

// Bound the pipe itself. A large untracked directory must not become an unbounded allocation.
fn git_read(path: &Path, args: &[&str]) -> String {
    #[cfg(test)]
    tests::GIT_READS.with(|count| count.set(count.get() + 1));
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
    fn locked_or_resume_candidate_skips_git_and_unknown_versions_use_legacy_text() {
        let (dir, db) = warm::tests::fixture();
        db.execute("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms)
            VALUES ('legacy','c',1,'system','context_checkpoint','',?1,1)",
            [json!({"handoff_state":{"version":42},"handoff":"legacy evidence"}).to_string()]).unwrap();
        let ws = WorkspaceDb::new(
            Arc::new(HostDb::open(dir.path()).unwrap()),
            "w".into(),
            dir.path().join("w"),
        );
        let locks = CheckoutIoLocks::new();
        let mut p = prepare(&db, "c", "next", true).unwrap().unwrap();
        p.repos.push(SessionRepoRow {
            workspace_repo_id: "repo".into(),
            session_id: "s".into(),
            repo_name: "test".into(),
            source_repo_id: String::new(),
            discovery_rel_path: String::new(),
            default_branch: String::new(),
            strategy: String::new(),
            canonical_rel_path: "missing".into(),
            branch_name: String::new(),
            base_ref: String::new(),
            base_oid: String::new(),
            checkout_phase: "ready".into(),
            checkout_error: None,
            write_lock_attempt_id: None,
            updated_at_ms: 1,
        });
        GIT_READS.with(|n| n.set(0));
        assert!(p.git(&ws, &locks, "w", &[]).unwrap().is_empty());
        assert!(p.render("").contains(STALE) && p.render("").contains("legacy evidence"));
        p.fallback = false;
        locks.with_repo_io_locks("w", "s", &["repo".into()], || {
            assert!(p.git(&ws, &locks, "w", &[]).unwrap().contains("locked"));
        });
        assert_eq!(GIT_READS.with(|n| n.get()), 0);
    }

    thread_local! { pub(super) static GIT_READS:std::cell::Cell<usize>=const {std::cell::Cell::new(0)}; }

    #[test]
    fn retries_move_items_and_replace_blockers_without_exposing_revoked_media() {
        let (_dir, db) = warm::tests::fixture();
        db.execute_batch("UPDATE main.attempts SET status='failed';
            UPDATE main.work_requests SET status='failed';
            INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms) VALUES
            ('u','c',1,'user','message','Unique goal',json_object('request_id','r'),1),
            ('f','c',2,'system','child_failed','old failure',json_object('delegation_id','del'),1)").unwrap();
        let first = prepare(&db, "c", "", false).unwrap().unwrap();
        assert_eq!(first.state.blockers.len(), 2);
        db.execute("INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms)
            VALUES ('cp','c',3,'system','context_checkpoint','',?1,1)",
            [json!({"handoff_state":first.state,"model":"old","interpretation":"stale"}).to_string()]).unwrap();
        assert!(
            !prepare(&db, "c", "r", false)
                .unwrap()
                .unwrap()
                .render("")
                .contains("Unique goal")
        );
        db.execute_batch("UPDATE main.timeline_items SET item_seq=4 WHERE item_id='u';
            UPDATE main.work_requests SET status='completed';
            INSERT INTO main.attempts(attempt_id,request_id,attempt_no,status,cwd,created_at_ms)
            VALUES ('a2','r',2,'completed','/tmp',2);
            INSERT INTO main.timeline_items(item_id,conversation_id,item_seq,role,kind,content,metadata_json,created_at_ms) VALUES
            ('ok','c',5,'system','child_completed','done devcroft:media/med-0123456789abcdef0123456789abcdef',json_object('delegation_id','del'),2)").unwrap();
        let next = prepare(&db, "c", "", false).unwrap().unwrap();
        assert!(next.state.blockers.is_empty());
        let text = next.render("");
        assert_eq!(text.matches("Unique goal").count(), 1);
        assert_eq!(text.matches("child_completed del").count(), 1);
        assert!(
            text.contains("[unavailable]")
                && !text.contains("old failure")
                && !text.contains("stale")
        );
        db.execute_batch(
            "UPDATE main.conversations SET kind='session_review' WHERE conversation_id='c'",
        )
        .unwrap();
        assert!(prepare(&db, "c", "", false).unwrap().is_none());
    }

    #[test]
    fn overflow_keeps_a_contiguous_suffix_and_git_headers() {
        let mut p = Prepared::default();
        let user = |seq, text| Excerpt {
            item_id: format!("i{seq}"),
            seq,
            role: "user".into(),
            text,
        };
        p.state.goal = Some(user(1, "goal".into()));
        p.state.user_turns = vec![
            user(2, "obsolete".into()),
            user(3, "correction".repeat(50)),
            user(4, "z".repeat(4990)),
        ];
        p.state.attempts = vec!["v".repeat(4095)];
        p.state.blockers.insert("b".into(), "b".repeat(3071));
        p.state.references = vec!["r".repeat(2047)];
        p.state.dialogue.push(user(5, "d".repeat(6143)));
        p.searchable = true;
        p.model = Some("test".into());
        p.interpretation = Some("z".repeat(2100));
        let full = p.delivery(&"f".repeat(8192));
        assert!(full.model.is_none() && full.omitted_model.as_deref() == Some("test"));
        assert!(!full.text.contains("Model interpretation only"));
        assert!(p.state.omitted_item_ids.is_empty());
        assert!(full.text.contains("by item_ids or query. i3 i2"));
        let frame = p.render(&format!(
            "### repo\n# branch.head main\n{}orphan-tail",
            "file\n".repeat(2000)
        ));
        assert!(frame.contains("goal") && !frame.contains("obsolete"));
        assert!(frame.contains("# branch.head main") && !frame.contains("orphan-tail"));
        assert!(frame.len() <= FRAME_LIMIT);
    }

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
