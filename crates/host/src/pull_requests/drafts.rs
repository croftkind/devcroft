use super::*;

pub(super) fn list_drafts_conn(
    conn: &Connection,
    pull_request_id: &str,
) -> Result<Vec<PrDraftCommentRecord>, HostError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {DRAFT_COLUMNS} FROM pr_draft_comments
         WHERE pull_request_id = ?1
         ORDER BY created_at_ms ASC, draft_id ASC"
    ))?;
    let rows = stmt
        .query_map([pull_request_id], decode_draft)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

pub(super) fn load_draft_conn(
    conn: &Connection,
    draft_id: &str,
) -> Result<PrDraftCommentRecord, HostError> {
    conn.query_row(
        &format!("SELECT {DRAFT_COLUMNS} FROM pr_draft_comments WHERE draft_id = ?1"),
        [draft_id],
        decode_draft,
    )
    .optional()?
    .ok_or_else(|| HostError::NotFound(format!("draft comment '{draft_id}' not found")))
}

pub(super) fn decode_draft(row: &Row<'_>) -> rusqlite::Result<PrDraftCommentRecord> {
    Ok(PrDraftCommentRecord {
        draft_id: row.get(0)?,
        pull_request_id: row.get(1)?,
        author_kind: row.get(2)?,
        head_oid: row.get(3)?,
        file_path: row.get(4)?,
        line_start: row.get(5)?,
        line_end: row.get(6)?,
        side: row.get(7)?,
        body: row.get(8)?,
        status: row.get(9)?,
        created_at_ms: row.get(10)?,
        submit_command_id: row.get(11)?,
        github_comment_id: row.get(12)?,
        github_review_id: row.get(13)?,
        submit_error: row.get(14)?,
        updated_at_ms: row.get(15)?,
    })
}

impl PullRequestManager {
    pub fn list_draft_comments(
        &self,
        req: ListPrDraftCommentsRequest,
    ) -> Result<ListPrDraftCommentsResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let drafts = db.with_conn(|conn| list_drafts_conn(conn, pr_id))?;
        Ok(ListPrDraftCommentsResponse { drafts })
    }

    pub fn upsert_draft_comment(
        &self,
        req: UpsertPrDraftCommentRequest,
    ) -> Result<PrDraftCommentRecord, HostError> {
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let file_path = require_text(&req.file_path, "file_path is required")?;
        let body = require_text(&req.body, "body is required")?;
        let author_kind = match req.author_kind.trim() {
            "" | "user" => "user",
            "agent" => "agent",
            other => {
                return Err(HostError::InvalidArgument(format!(
                    "invalid author_kind '{other}'"
                )));
            }
        };
        let side = match req.side.trim() {
            "" | "RIGHT" => "RIGHT",
            "LEFT" => "LEFT",
            other => {
                return Err(HostError::InvalidArgument(format!(
                    "invalid diff side '{other}'"
                )));
            }
        };
        let line_start = req.line_start;
        let line_end = if req.line_end <= 0 {
            line_start
        } else {
            req.line_end
        };
        if line_start < 1 || line_end < line_start {
            return Err(HostError::InvalidArgument(
                "line_start must be >= 1 and line_end >= line_start".into(),
            ));
        }

        let db = self.registry.open(&req.workspace_id)?;
        let requested_draft_id = req.draft_id.trim();
        let requested_head_oid = req.head_oid.trim();

        let (draft, _) = db.with_tx_post_commit(
            |tx| {

                let pr = find_pr_by_id(tx, db.workspace_id(), pr_id)?
                    .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
                let head_oid = if requested_head_oid.is_empty() {
                    pr.head_oid.as_str()
                } else {
                    requested_head_oid
                };
                let now = now_ms();
                let draft_id = if requested_draft_id.is_empty() {
                    let id = format!("draft-{}", Uuid::new_v4());
                    tx.execute(
                        "INSERT INTO main.pr_draft_comments (
                             draft_id, pull_request_id, author_kind, head_oid, file_path,
                             line_start, line_end, side, body, status, created_at_ms, updated_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 'draft', ?10, ?10)",
                        params![
                            id,
                            pr_id,
                            author_kind,
                            head_oid,
                            file_path,
                            line_start,
                            line_end,
                            side,
                            body,
                            now
                        ],
                    )?;
                    id
                } else {
                    let existing_status: Option<String> = tx
                        .query_row(
                            "SELECT status FROM pr_draft_comments WHERE draft_id = ?1 AND pull_request_id = ?2",
                            params![requested_draft_id, pr_id],
                            |r| r.get(0),
                        )
                        .optional()?;
                    match existing_status.as_deref() {
                        None => {
                            return Err(HostError::NotFound(format!(
                                "draft comment '{requested_draft_id}' not found"
                            )));
                        }
                        Some("draft") => {}
                        Some(other) => {
                            return Err(HostError::FailedPrecondition(format!(
                                "draft comment '{requested_draft_id}' in status '{other}' cannot be edited"
                            )));
                        }
                    }
                    tx.execute(
                        "UPDATE main.pr_draft_comments
                         SET head_oid = ?1, file_path = ?2, line_start = ?3, line_end = ?4,
                             side = ?5, body = ?6, submit_error = '', updated_at_ms = ?7
                         WHERE draft_id = ?8",
                        params![
                            head_oid,
                            file_path,
                            line_start,
                            line_end,
                            side,
                            body,
                            now,
                            requested_draft_id
                        ],
                    )?;
                    requested_draft_id.to_owned()
                };

                let evt = pr_event(
                    tx,
                    db.workspace_id(),
                    &pr.session_id,
                    pr_id,
                    "pr_draft_comment_updated",
                )?;
                let draft = load_draft_conn(tx, &draft_id)?;
                Ok((draft, Some(evt)))
            },
            |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
        )?;
        Ok(draft)
    }

    pub fn discard_draft_comment(
        &self,
        req: DiscardPrDraftCommentRequest,
    ) -> Result<PrDraftCommentRecord, HostError> {
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let draft_id = require_text(&req.draft_id, "draft_id is required")?;
        let db = self.registry.open(&req.workspace_id)?;

        let (draft, _) = db.with_tx_post_commit(
            |tx| {

                let status: Option<String> = tx
                    .query_row(
                        "SELECT status FROM pr_draft_comments WHERE draft_id = ?1 AND pull_request_id = ?2",
                        params![draft_id, pr_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                match status.as_deref() {
                    None => {
                        return Err(HostError::NotFound(format!(
                            "draft comment '{draft_id}' not found"
                        )));
                    }
                    Some("draft") | Some("discarded") => {}
                    Some(other) => {
                        return Err(HostError::FailedPrecondition(format!(
                            "draft comment '{draft_id}' in status '{other}' cannot be discarded"
                        )));
                    }
                }
                tx.execute(
                    "UPDATE main.pr_draft_comments SET status = 'discarded', updated_at_ms = ?1 WHERE draft_id = ?2",
                    params![now_ms(), draft_id],
                )?;

                let evt = pr_event(tx, db.workspace_id(), "", pr_id, "pr_draft_comment_updated")?;
                Ok((load_draft_conn(tx, draft_id)?, Some(evt)))
            },
            |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
        )?;
        Ok(draft)
    }

    pub async fn submit_review(
        &self,
        req: SubmitPrReviewRequest,
    ) -> Result<SubmitPrReviewResponse, HostError> {
        let command_id = require_text(&req.command_id, "command_id is required")?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let db = self.registry.open(&req.workspace_id)?;

        let event = req.event.trim().to_ascii_uppercase();
        let body = req.body.trim().to_owned();
        let mode = req.mode.trim().to_ascii_lowercase();
        let draft_ids: Vec<String> = req
            .draft_ids
            .iter()
            .map(|id| id.trim().to_owned())
            .filter(|id| !id.is_empty())
            .collect();

        let is_single_comment = mode == "single_comment"
            || (mode.is_empty() && draft_ids.len() == 1 && event.is_empty() && body.is_empty());

        if is_single_comment {
            if draft_ids.len() != 1 {
                return Err(HostError::InvalidArgument(
                    "single_comment submission requires exactly one draft_id".into(),
                ));
            }
        } else {
            if !matches!(event.as_str(), "COMMENT" | "APPROVE" | "REQUEST_CHANGES") {
                return Err(HostError::InvalidArgument(
                    "event must be COMMENT, APPROVE, or REQUEST_CHANGES".into(),
                ));
            }
            if event == "COMMENT" && body.is_empty() && draft_ids.is_empty() {
                return Err(HostError::InvalidArgument(
                    "COMMENT review requires a body or at least one draft comment".into(),
                ));
            }
        }

        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
        let _guard = self
            .lock(db.workspace_id(), &pr.workspace_repo_id, pr.pr_number)
            .await;

        let origin = db
            .with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "The repository is no longer registered in this workspace".into(),
                )
            })?;
        let gh = self.gh_for_workspace(&db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;

        // Durable write-ahead transition: `draft` -> `submitting`.
        let now = now_ms();
        let target_drafts: Vec<PrDraftCommentRecord> = db.with_tx(|tx| {
            let current_pr = find_pr_by_id(tx, db.workspace_id(), pr_id)?
                .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
            let mut loaded = Vec::with_capacity(draft_ids.len());
            for draft_id in &draft_ids {
                let d = load_draft_conn(tx, draft_id)?;
                if d.pull_request_id != pr_id {
                    return Err(HostError::InvalidArgument(format!(
                        "draft '{draft_id}' does not belong to pull request '{pr_id}'"
                    )));
                }
                if d.status != "draft" {
                    return Err(HostError::FailedPrecondition(format!(
                        "draft '{draft_id}' is in status '{}', expected 'draft'",
                        d.status
                    )));
                }
                if d.head_oid != current_pr.head_oid {
                    return Err(HostError::FailedPrecondition(format!(
                        "draft '{draft_id}' is outdated (pinned to {}, current head is {})",
                        d.head_oid, current_pr.head_oid
                    )));
                }
                loaded.push(d);
            }
            for d in &loaded {
                tx.execute(
                    "UPDATE main.pr_draft_comments
                     SET status = 'submitting', submit_command_id = ?1,
                         submit_error = '', updated_at_ms = ?2
                     WHERE draft_id = ?3",
                    params![command_id, now, d.draft_id],
                )?;
            }
            Ok(loaded)
        })?;

        // Call GitHub API outside SQLite transaction.
        let post_result: Result<(String, HashMap<String, String>), String> = if is_single_comment {
            let draft = &target_drafts[0];
            let mut payload = json!({
                "body": draft.body,
                "commit_id": draft.head_oid,
                "path": draft.file_path,
                "line": draft.line_end,
                "side": draft.side,
            });
            if draft.line_start != draft.line_end {
                payload["start_line"] = json!(draft.line_start);
                payload["start_side"] = json!(draft.side);
            }
            let endpoint = format!("repos/{}/pulls/{}/comments", repo.slug, pr.pr_number);
            run_gh_write_json(self.registry.data_root(), &gh, &endpoint, &payload)
                .await
                .map(|val| {
                    let comment_id = val["id"]
                        .as_i64()
                        .map(|n| n.to_string())
                        .or_else(|| val["id"].as_str().map(str::to_owned))
                        .unwrap_or_default();
                    let mut map = HashMap::new();
                    map.insert(draft.draft_id.clone(), comment_id);
                    (String::new(), map)
                })
        } else {
            let comments_json: Vec<Value> = target_drafts
                .iter()
                .map(|d| {
                    let mut item = json!({
                        "path": d.file_path,
                        "line": d.line_end,
                        "side": d.side,
                        "body": d.body,
                    });
                    if d.line_start != d.line_end {
                        item["start_line"] = json!(d.line_start);
                        item["start_side"] = json!(d.side);
                    }
                    item
                })
                .collect();
            let mut payload = json!({
                "commit_id": pr.head_oid,
                "event": event,
                "body": body,
            });
            if !comments_json.is_empty() {
                payload["comments"] = Value::Array(comments_json);
            }
            let endpoint = format!("repos/{}/pulls/{}/reviews", repo.slug, pr.pr_number);
            run_gh_write_json(self.registry.data_root(), &gh, &endpoint, &payload)
                .await
                .map(|val| {
                    let review_id = val["id"]
                        .as_i64()
                        .map(|n| n.to_string())
                        .or_else(|| val["id"].as_str().map(str::to_owned))
                        .unwrap_or_default();
                    (review_id, HashMap::new())
                })
        };

        match post_result {
            Ok((review_id, comment_ids)) => {
                #[cfg(any(test, feature = "dev-seed"))]
                if let Some(hook) = self
                    .test_hooks()
                    .and_then(|h| h.after_github_submit_before_commit.clone())
                {
                    hook(pr_id, command_id)?;
                }

                let (drafts, _) = db.with_tx_post_commit(
                    |tx| {
                        let done_at = now_ms();
                        for d in &target_drafts {
                            let gh_comment_id =
                                comment_ids.get(&d.draft_id).cloned().unwrap_or_default();
                            tx.execute(
                                "UPDATE main.pr_draft_comments
                                 SET status = 'submitted', github_comment_id = ?1,
                                     github_review_id = ?2, submit_error = '', updated_at_ms = ?3
                                 WHERE draft_id = ?4",
                                params![gh_comment_id, review_id, done_at, d.draft_id],
                            )?;
                        }

                        let evt = pr_event(
                            tx,
                            db.workspace_id(),
                            &pr.session_id,
                            pr_id,
                            "pr_review_submitted",
                        )?;
                        let all = list_drafts_conn(tx, pr_id)?;
                        Ok((all, Some(evt)))
                    },
                    |(_, evt)| self.publish(db.workspace_id(), evt.as_ref()),
                )?;
                Ok(SubmitPrReviewResponse {
                    drafts,
                    github_review_id: review_id,
                    deduplicated: false,
                })
            }
            Err(err_msg) => {
                let _ = db.with_tx(|tx| {
                    let failed_at = now_ms();
                    for d in &target_drafts {
                        tx.execute(
                            "UPDATE main.pr_draft_comments
                             SET status = 'draft', submit_error = ?1, updated_at_ms = ?2
                             WHERE draft_id = ?3 AND status = 'submitting'",
                            params![err_msg, failed_at, d.draft_id],
                        )?;
                    }
                    Ok(())
                });
                Err(HostError::FailedPrecondition(err_msg))
            }
        }
    }

    /// An interrupted POST may have reached GitHub. Never guess from matching comments or retry it automatically.
    pub fn release_interrupted_drafts(&self) -> Result<usize, HostError> {
        let mut count = 0;
        for db in self.registry.list()? {
            count+=db.with_tx(|conn| Ok(conn.execute("UPDATE main.pr_draft_comments SET status='draft', submit_error='Submission interrupted. Check GitHub before resubmitting.' WHERE status='submitting'",[])?))?;
        }
        Ok(count)
    }
}
