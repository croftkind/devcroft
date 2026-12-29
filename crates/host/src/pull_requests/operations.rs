use super::*;

fn validate_comment_id(id: &str) -> Result<(), HostError> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return Err(HostError::InvalidArgument(
            "comment_id must contain only ASCII digits".into(),
        ));
    }
    Ok(())
}

impl PullRequestManager {
    pub async fn get_diff(
        &self,
        req: GetPullRequestDiffRequest,
    ) -> Result<GetPullRequestDiffResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{id}' not found")))?;
        #[cfg(any(test, feature = "dev-seed"))]
        if crate::seed::pull_request::matches(&pr) {
            let diff_text = crate::seed::pull_request::diff(self.registry.data_root(), &pr).await?;
            return Ok(GetPullRequestDiffResponse {
                pull_request_id: pr.pull_request_id,
                base_oid: pr.base_oid,
                head_oid: pr.head_oid,
                files: parse_unified_diff(&diff_text),
                diff_text,
            });
        }
        let diff_text = {
            let origin = db
                .with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
                .ok_or_else(|| {
                    HostError::FailedPrecondition(
                        "The repository is no longer registered in this workspace".into(),
                    )
                })?;
            let gh = self.gh_for_workspace(&db)?;
            let repo = GitHubRepo::from_origin(&origin, gh.host())?;
            let repo_arg = repo.repo_arg();
            let output = run_gh_read(
                self.registry.data_root(),
                &gh,
                &["pr", "diff", &pr.pr_number.to_string(), "--repo", &repo_arg],
                MAX_GH_DIFF_OUTPUT,
            )
            .await
            .map_err(HostError::FailedPrecondition)?;
            String::from_utf8_lossy(&output).into_owned()
        };
        let files = parse_unified_diff(&diff_text);
        Ok(GetPullRequestDiffResponse {
            pull_request_id: pr.pull_request_id,
            base_oid: pr.base_oid,
            head_oid: pr.head_oid,
            diff_text,
            files,
        })
    }

    pub async fn list_comments(
        &self,
        req: ListPullRequestCommentsRequest,
    ) -> Result<ListPullRequestCommentsResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{id}' not found")))?;
        #[cfg(any(test, feature = "dev-seed"))]
        if crate::seed::pull_request::matches(&pr) {
            return Ok(ListPullRequestCommentsResponse {
                comments: crate::seed::pull_request::comments(&pr),
            });
        }
        let origin = db
            .with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "The repository is no longer registered in this workspace".into(),
                )
            })?;
        let gh = self.gh_for_workspace(&db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;
        let comments = fetch_pr_comments(self.registry.data_root(), &gh, &repo, pr.pr_number)
            .await
            .map_err(HostError::FailedPrecondition)?;
        Ok(ListPullRequestCommentsResponse { comments })
    }

    pub async fn reply_to_comment(
        &self,
        req: ReplyToPrCommentRequest,
    ) -> Result<ReplyToPrCommentResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let body = require_text(&req.body, "Reply body is required")?;
        let thread_id = req.thread_id.trim().to_owned();
        let comment_id = &req.comment_id;
        if thread_id.is_empty() {
            validate_comment_id(comment_id)?;
        }

        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
        let origin = db
            .with_conn(|conn| registered_origin(conn, &pr.workspace_repo_id))?
            .ok_or_else(|| {
                HostError::FailedPrecondition(
                    "The repository is no longer registered in this workspace".into(),
                )
            })?;
        let gh = self.gh_for_workspace(&db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;

        let comment = if !thread_id.is_empty() {
            let query = "mutation($threadId: ID!, $body: String!) {
                addPullRequestReviewThreadReply(input: { pullRequestReviewThreadId: $threadId, body: $body }) {
                    comment {
                        databaseId
                        body
                        createdAt
                        url
                        author { login }
                        path
                        line
                        originalLine
                        pullRequestReview { databaseId }
                    }
                }
            }";
            let resp = run_gh_write_json(
                self.registry.data_root(),
                &gh,
                "graphql",
                &json!({
                    "query": query,
                    "variables": { "threadId": thread_id, "body": body }
                }),
            )
            .await
            .map_err(HostError::FailedPrecondition)?;
            if let Some(msg) = graphql_error_message(&resp) {
                return Err(HostError::FailedPrecondition(msg));
            }
            let c = resp
                .pointer("/data/addPullRequestReviewThreadReply/comment")
                .ok_or_else(|| {
                    HostError::FailedPrecondition("GitHub did not return the reply comment".into())
                })?;
            PrGitHubComment {
                comment_id: json_id(&c["databaseId"]),
                review_id: json_id(&c["pullRequestReview"]["databaseId"]),
                thread_id,
                author: c
                    .pointer("/author/login")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind: "review_comment".to_owned(),
                state: String::new(),
                file_path: c["path"].as_str().unwrap_or_default().to_owned(),
                line: c["line"]
                    .as_i64()
                    .or_else(|| c["originalLine"].as_i64())
                    .unwrap_or(0) as i32,
                side: "RIGHT".to_owned(),
                body: c["body"].as_str().unwrap_or(body).to_owned(),
                created_at_ms: parse_iso_ms(c["createdAt"].as_str()),
                url: c["url"].as_str().unwrap_or_default().to_owned(),
                outdated: false,
                resolved: false,
            }
        } else {
            let endpoint = format!(
                "repos/{}/pulls/{}/comments/{}/replies",
                repo.slug, pr.pr_number, comment_id
            );
            let v = run_gh_write_json(
                self.registry.data_root(),
                &gh,
                &endpoint,
                &json!({ "body": body }),
            )
            .await
            .map_err(HostError::FailedPrecondition)?;
            PrGitHubComment {
                comment_id: json_id(&v["id"]),
                review_id: json_id(&v["pull_request_review_id"]),
                thread_id: String::new(),
                author: v
                    .pointer("/user/login")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind: "review_comment".to_owned(),
                state: String::new(),
                file_path: v["path"].as_str().unwrap_or_default().to_owned(),
                line: v["line"]
                    .as_i64()
                    .or_else(|| v["original_line"].as_i64())
                    .unwrap_or(0) as i32,
                side: v["side"].as_str().unwrap_or("RIGHT").to_owned(),
                body: v["body"].as_str().unwrap_or(body).to_owned(),
                created_at_ms: parse_iso_ms(v["created_at"].as_str()),
                url: v["html_url"].as_str().unwrap_or_default().to_owned(),
                outdated: false,
                resolved: false,
            }
        };

        Ok(ReplyToPrCommentResponse {
            comment: Some(comment),
        })
    }

    pub async fn set_thread_resolved(
        &self,
        req: SetPrThreadResolvedRequest,
    ) -> Result<SetPrThreadResolvedResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let thread_id = require_text(&req.thread_id, "thread_id is required")?;
        let _pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
        let gh = self.gh_for_workspace(&db)?;

        let (mutation_name, query) = if req.resolved {
            (
                "resolveReviewThread",
                "mutation($threadId: ID!) { resolveReviewThread(input: { threadId: $threadId }) { thread { id isResolved } } }",
            )
        } else {
            (
                "unresolveReviewThread",
                "mutation($threadId: ID!) { unresolveReviewThread(input: { threadId: $threadId }) { thread { id isResolved } } }",
            )
        };
        let resp = run_gh_write_json(
            self.registry.data_root(),
            &gh,
            "graphql",
            &json!({
                "query": query,
                "variables": { "threadId": thread_id }
            }),
        )
        .await
        .map_err(HostError::FailedPrecondition)?;
        if let Some(msg) = graphql_error_message(&resp) {
            return Err(HostError::FailedPrecondition(msg));
        }
        let resolved = resp
            .pointer(&format!("/data/{mutation_name}/thread/isResolved"))
            .and_then(Value::as_bool)
            .unwrap_or(req.resolved);
        Ok(SetPrThreadResolvedResponse {
            thread_id: thread_id.to_owned(),
            resolved,
        })
    }

    pub async fn create_pull_request(
        &self,
        req: CreatePullRequestRequest,
    ) -> Result<PullRequestRecord, HostError> {
        let session_id = require_text(&req.session_id, "session_id is required")?;
        let repo_id = require_text(&req.workspace_repo_id, "workspace_repo_id is required")?;
        let title = require_text(&req.title, "Pull request title is required")?;
        let body = req.body.trim().to_owned();
        let db = self.registry.open(&req.workspace_id)?;

        let (origin, repo_name, canonical_rel, session_base_ref, default_branch, source_id) = db
            .with_conn(|conn| {
                // Reject missing or out-of-workspace tasks before pushing or creating a PR.
                for task_id in &req.task_ids {
                    crate::tasks::require_task(conn, task_id)?;
                }
                conn.query_row(
                    "SELECT wr.clone_url, src.repo_name, tr.canonical_rel_path,
                            tr.base_ref, wr.default_branch, wr.source_repo_id
                     FROM session_repos tr
                     JOIN checkout_repos wr ON wr.workspace_repo_id = tr.workspace_repo_id
                     JOIN workspace_repos src ON src.workspace_repo_id = wr.source_repo_id
                     WHERE tr.session_id = ?1 AND tr.workspace_repo_id = ?2",
                    params![session_id, repo_id],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, String>(3)?,
                            row.get::<_, String>(4)?,
                            row.get::<_, String>(5)?,
                        ))
                    },
                )
                .optional()?
                .ok_or_else(|| {
                    HostError::NotFound(format!(
                        "Repository '{repo_id}' was not found in session '{session_id}'"
                    ))
                })
            })?;

        let ws_dir = self.registry.workspace_dir(&req.workspace_id)?;
        let repo_path = ws_dir.join(&canonical_rel);
        let inspect_path = repo_path.clone();
        let branch_state = tokio::task::spawn_blocking(move || {
            crate::checkouts::inspect_repo_current_branch(&inspect_path)
        })
        .await
        .map_err(|err| HostError::Internal(anyhow::anyhow!("branch inspect worker: {err}")))?;
        let head = match branch_state {
            Ok(crate::checkouts::RepoBranchState::Branch(branch)) => branch,
            Ok(crate::checkouts::RepoBranchState::Detached) => {
                return Err(HostError::FailedPrecondition(
                    "Cannot create pull request while repository is in detached HEAD state; check out a branch first".into(),
                ));
            }
            Err(err) => {
                return Err(HostError::FailedPrecondition(format!(
                    "Unable to determine current branch for repository checkout: {err}"
                )));
            }
        };
        let raw_base = [
            req.base_ref.trim(),
            session_base_ref.trim(),
            default_branch.trim(),
        ]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("main");
        let base = raw_base
            .strip_prefix("refs/remotes/origin/")
            .or_else(|| raw_base.strip_prefix("origin/"))
            .or_else(|| raw_base.strip_prefix("refs/heads/"))
            .unwrap_or(raw_base)
            .to_owned();

        let gh = self.gh_for_workspace(&db)?;
        let repo = GitHubRepo::from_origin(&origin, gh.host())?;
        let git_identity = ProfileGitIdentity::from_profile(&self.workspace_profile(&db)?);

        // Push current HEAD to the remote branch before creating the PR.
        let push_head = head.clone();
        let ssh_cmd = git_identity.ssh_command().map(str::to_owned);
        tokio::task::spawn_blocking(move || {
            run_git(
                &repo_path,
                &["push", "-u", "--", "origin", &format!("HEAD:{push_head}")],
                ssh_cmd.as_deref(),
            )
        })
        .await
        .map_err(|err| HostError::Internal(anyhow::anyhow!("git push session failed: {err}")))??;

        let endpoint = format!("repos/{}/pulls", repo.slug);
        let created = match run_gh_write_json(
            self.registry.data_root(),
            &gh,
            &endpoint,
            &json!({
                "title": title,
                "body": body,
                "head": head,
                "base": base,
                "draft": req.draft,
            }),
        )
        .await
        {
            Ok(v) => v,
            Err(create_err) => {
                // Reconcile if a previous attempt already created an open PR for this exact
                // head + base pair.
                let existing = find_open_pr_for_head_and_base(
                    self.registry.data_root(),
                    &gh,
                    &repo,
                    &head,
                    &base,
                )
                .await;
                match existing {
                    Some(v) => v,
                    None => return Err(HostError::FailedPrecondition(create_err)),
                }
            }
        };
        let number = created["number"].as_i64().ok_or_else(|| {
            HostError::FailedPrecondition("GitHub did not return a pull request number".into())
        })?;

        let repo_id = source_id.as_str();
        let _guard = self.lock(&req.workspace_id, repo_id, number).await;
        let fallback_snapshot =
            snapshot_from_rest_pr(&created, number, title, &body, &head, &base, req.draft);
        let mut snapshot = self
            .fetch(&db, &repo, number, None)
            .await
            .unwrap_or(fallback_snapshot);
        snapshot.authored_by_me = Some(true);
        let pr_id = format!("pr-{}", Uuid::new_v4());
        let now = now_ms();
        let record = db
            .with_tx_post_commit(
                |tx| {
                    let existing = find_pr(tx, &req.workspace_id, repo_id, number)?;
                    validate_link_owner(existing.as_ref(), session_id)?;
                    let saved_id: String = tx.query_row(
                        "INSERT INTO main.pull_requests (
                            pull_request_id, workspace_repo_id, pr_number, session_id, title, author, state,
                            base_ref, head_ref, base_oid, head_oid, checks_json, synced_at_ms, url,
                            body, is_draft, review_decision, participating, repo_name, updated_at_ms,
                            notification_fingerprint
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?13, ?20)
                         ON CONFLICT(workspace_repo_id, pr_number) DO UPDATE SET
                            session_id = excluded.session_id, title = excluded.title, author = excluded.author,
                            state = excluded.state, base_ref = excluded.base_ref, head_ref = excluded.head_ref,
                            base_oid = excluded.base_oid, head_oid = excluded.head_oid, checks_json = excluded.checks_json,
                            synced_at_ms = excluded.synced_at_ms, url = excluded.url, refresh_error = '',
                            body = excluded.body, is_draft = excluded.is_draft, review_decision = excluded.review_decision,
                            participating = excluded.participating, repo_name = excluded.repo_name,
                            updated_at_ms = excluded.updated_at_ms RETURNING pull_request_id",
                        params![
                            pr_id,
                            repo_id,
                            number,
                            session_id,
                            snapshot.title,
                            snapshot.author,
                            snapshot.state,
                            snapshot.base_ref,
                            snapshot.head_ref,
                            snapshot.base_oid,
                            snapshot.head_oid,
                            snapshot.checks_json,
                            now,
                            snapshot.url,
                            snapshot.body,
                            snapshot.is_draft,
                            snapshot.review_decision,
                            snapshot.participating,
                            repo_name,
                            snapshot.fingerprint(),
                        ],
                        |row| row.get(0),
                    )?;
                    snapshot.save_dashboard(tx, repo_id)?;
                    link_created_pr(tx, &req, session_id, &saved_id)
                },
                |(_, events)| {
                    for event in events {
                        self.events.publish_workspace(&req.workspace_id, event.clone());
                    }
                    Ok(())
                },
            )?
            .0;

        Ok(record)
    }

    pub async fn merge_pull_request(
        &self,
        req: MergePullRequestRequest,
    ) -> Result<PullRequestRecord, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let method = match req.method.trim().to_ascii_lowercase().as_str() {
            "" | "merge" => "merge",
            "squash" => "squash",
            "rebase" => "rebase",
            other => {
                return Err(HostError::InvalidArgument(format!(
                    "Unsupported merge method '{other}'; expected merge, squash, or rebase"
                )));
            }
        };

        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
        let guard = self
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

        // Resolve the actual head repository before merging so fork PRs never target
        // an unrelated branch of the same name in the base repository.
        let delete_target = if req.delete_branch {
            fetch_pr_head_delete_target(self.registry.data_root(), &gh, &repo, pr.pr_number).await
        } else {
            None
        };

        let merge_ep = format!("repos/{}/pulls/{}/merge", repo.slug, pr.pr_number);
        run_gh_api_json(
            self.registry.data_root(),
            &gh,
            "PUT",
            &merge_ep,
            &json!({ "merge_method": method }),
        )
        .await
        .map_err(HostError::FailedPrecondition)?;

        if let Some(ref_ep) = delete_target {
            let _ = run_gh_api_json(
                self.registry.data_root(),
                &gh,
                "DELETE",
                &ref_ep,
                &json!({}),
            )
            .await;
        }

        // Release the per-PR lock before calling `refresh`, which acquires it internally.
        drop(guard);
        self.refresh(&db, pr, None).await?;
        db.with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))
    }

    pub async fn rerun_pr_checks(
        &self,
        req: RerunPrChecksRequest,
    ) -> Result<RerunPrChecksResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let pr_id = require_text(&req.pull_request_id, "pull_request_id is required")?;
        let pr = db
            .with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?
            .ok_or_else(|| HostError::NotFound(format!("Pull request '{pr_id}' not found")))?;
        let guard = self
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

        if pr.head_oid.trim().is_empty() {
            return Err(HostError::FailedPrecondition(
                "Pull request head commit SHA is unavailable; sync the PR first.".into(),
            ));
        }

        let runs_ep = format!(
            "repos/{}/actions/runs?head_sha={}&per_page=30",
            repo.slug,
            pr.head_oid.trim()
        );
        let out = run_gh_read(
            self.registry.data_root(),
            &gh,
            &["api", &runs_ep, "--hostname", gh.host()],
            MAX_GH_OUTPUT,
        )
        .await
        .map_err(HostError::FailedPrecondition)?;
        let parsed: Value = serde_json::from_slice(&out).map_err(|_| {
            HostError::FailedPrecondition("GitHub returned invalid workflow runs JSON".into())
        })?;
        let runs = parsed["workflow_runs"]
            .as_array()
            .cloned()
            .unwrap_or_default();

        let mut target_run_ids = Vec::new();
        for run in &runs {
            let status = run["status"].as_str().unwrap_or_default();
            if status != "completed" {
                continue;
            }
            let conclusion = run["conclusion"].as_str().unwrap_or_default();
            if req.failed_only
                && !matches!(
                    conclusion,
                    "failure" | "timed_out" | "cancelled" | "action_required"
                )
            {
                continue;
            }
            if let Some(id) = run["id"].as_i64() {
                target_run_ids.push(id);
            }
        }

        if target_run_ids.is_empty() {
            return Err(HostError::FailedPrecondition(if req.failed_only {
                "No failed GitHub Actions runs found for the current commit.".into()
            } else {
                "No completed GitHub Actions runs found for the current commit.".into()
            }));
        }

        let suffix = if req.failed_only {
            "rerun-failed-jobs"
        } else {
            "rerun"
        };
        let mut rerun_count = 0u32;
        let mut last_err: Option<String> = None;
        for run_id in target_run_ids {
            let ep = format!("repos/{}/actions/runs/{run_id}/{suffix}", repo.slug);
            match run_gh_api_json(self.registry.data_root(), &gh, "POST", &ep, &json!({})).await {
                Ok(_) => rerun_count += 1,
                Err(err) => last_err = Some(err),
            }
        }
        if rerun_count == 0 {
            return Err(HostError::FailedPrecondition(last_err.unwrap_or_else(
                || "Failed to re-run GitHub Actions workflows.".into(),
            )));
        }

        // Release the per-PR lock before calling `refresh`, which acquires it internally.
        drop(guard);
        self.refresh(&db, pr, None).await?;
        let updated = db.with_conn(|conn| find_pr_by_id(conn, db.workspace_id(), pr_id))?;
        Ok(RerunPrChecksResponse {
            rerun_count,
            pull_request: updated,
        })
    }
}

fn link_created_pr(
    tx: &Transaction<'_>,
    req: &CreatePullRequestRequest,
    session_id: &str,
    saved_id: &str,
) -> Result<(PullRequestRecord, Vec<EventEnvelope>), HostError> {
    let workspace = &req.workspace_id;
    let mut events = vec![pr_event(
        tx,
        workspace,
        session_id,
        saved_id,
        "pull_request_linked",
    )?];
    for task_id in &req.task_ids {
        if crate::tasks::link_task_pull_request_in_tx(tx, task_id, saved_id)? {
            events.push(append_stream_event(
                tx,
                &format!("workspace:{workspace}"),
                "task_pull_request_linked",
                &json!({ "task_id": task_id }),
            )?);
        }
    }
    let saved = find_pr_by_id(tx, workspace, saved_id)?.ok_or_else(|| {
        HostError::Internal(anyhow::anyhow!(
            "Created PR record disappeared after insert"
        ))
    })?;
    Ok((saved, events))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn created_pr_links_selected_tasks_once_and_preserves_existing_links() {
        let root = tempfile::tempdir().unwrap();
        let host = Arc::new(crate::db::HostDb::open(root.path()).unwrap());
        host.with_tx(|tx| {
            tx.execute_batch("
                INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('p','P',1,1);
                INSERT INTO workspaces(workspace_id,profile_id,name,created_at_ms,updated_at_ms) VALUES ('w','p','W',1,1);
            ")?;
            Ok(())
        }).unwrap();
        let db = WorkspaceDb::new(host, "w".into(), root.path().into());
        db.with_tx(|tx| {
            tx.execute_batch("
                INSERT INTO main.workspace_repos(workspace_repo_id,repo_name,clone_url,discovery_rel_path,default_branch,created_at_ms)
                    VALUES ('r','api','local','repos/api','main',1);
                INSERT INTO main.tasks(task_id,task_number,title,created_at_ms,updated_at_ms)
                    VALUES ('a',1,'Existing',1,1),('b',2,'Selected',1,1),('c',3,'Unselected',1,1);
                INSERT INTO main.pull_requests(pull_request_id,workspace_repo_id,pr_number,title,author,state,base_ref,head_ref,base_oid,head_oid,synced_at_ms,repo_name)
                    VALUES ('pr','r',7,'Ship','me','open','main','feature','a','b',1,'api');
                INSERT INTO main.task_pull_requests(task_id,pull_request_id,created_at_ms) VALUES ('a','pr',1);
            ")?;
            Ok(())
        }).unwrap();
        let mut req = CreatePullRequestRequest {
            workspace_id: "w".into(),
            task_ids: vec!["b".into(), "b".into()],
            ..Default::default()
        };
        let (saved, events) = db
            .with_tx(|tx| link_created_pr(tx, &req, "s", "pr"))
            .unwrap();
        assert_eq!(saved.task_ids, ["a", "b"]);
        assert_eq!(events.len(), 2);
        assert_eq!(events[1].kind, "task_pull_request_linked");
        assert_eq!(events[1].payload_json, r#"{"task_id":"b"}"#);
        req.task_ids = vec!["c".into(), "missing".into()];
        assert!(matches!(
            db.with_tx(|tx| link_created_pr(tx, &req, "s", "pr")),
            Err(HostError::NotFound(_))
        ));
        let saved = db
            .with_conn(|conn| find_pr_by_id(conn, "w", "pr"))
            .unwrap()
            .unwrap();
        assert_eq!(saved.task_ids, ["a", "b"]);
    }

    #[test]
    fn rest_reply_requires_an_ascii_numeric_comment_id() {
        assert!(validate_comment_id("1234567890").is_ok());
        for id in [
            "",
            " ",
            " 123",
            "1/../../issues",
            "%2e%2e",
            "12?x",
            "12#x",
            "+1",
            "１２",
        ] {
            assert!(matches!(
                validate_comment_id(id),
                Err(HostError::InvalidArgument(_))
            ));
        }
    }
}
