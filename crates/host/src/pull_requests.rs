use std::{
    collections::HashMap,
    env,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use devcroft_next_protocol::v1::{
    EventEnvelope, LinkTaskPullRequestRequest, LinkTaskPullRequestResponse,
    ListPullRequestsRequest, ListPullRequestsResponse, PullRequestRecord, SyncPullRequestsRequest,
    SyncPullRequestsResponse, UnlinkTaskPullRequestRequest, UnlinkTaskPullRequestResponse,
};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::Command,
    sync::OwnedMutexGuard,
    time::timeout,
};
use uuid::Uuid;

use crate::{
    db::{
        EventBus, WorkspaceDb, WorkspaceRegistry, append_stream_event, insert_receipt,
        lookup_receipt,
    },
    error::{HostError, hash_payload, now_ms, require_text},
    profiles::ProfileManager,
};

const PR_FIELDS: &str =
    "number,url,title,author,state,baseRefName,headRefName,baseRefOid,headRefOid,statusCheckRollup";
const PR_COLUMNS: &str = "pull_request_id, workspace_repo_id, pr_number, title, author, state,
                         base_ref, head_ref, base_oid, head_oid, watched, task_id, checks_json,
                         synced_at_ms, url, refresh_error";
const MAX_GH_OUTPUT: usize = 2 * 1024 * 1024;
const LINK: &str = "link_task_pull_request";
const UNLINK: &str = "unlink_task_pull_request";

type PullRequestKey = (String, String, i64);

pub(crate) struct PullRequestManager {
    registry: Arc<WorkspaceRegistry>,
    profiles: Arc<ProfileManager>,
    events: Arc<EventBus>,
    locks: Mutex<HashMap<PullRequestKey, Weak<tokio::sync::Mutex<()>>>>,
}

impl PullRequestManager {
    pub fn new(
        registry: Arc<WorkspaceRegistry>,
        profiles: Arc<ProfileManager>,
        events: Arc<EventBus>,
    ) -> Self {
        Self {
            registry,
            profiles,
            events,
            locks: Mutex::default(),
        }
    }

    pub fn list(
        &self,
        req: ListPullRequestsRequest,
    ) -> Result<ListPullRequestsResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let state = req.state.trim();
        if !matches!(state, "" | "open" | "closed" | "merged") {
            return Err(HostError::InvalidArgument(
                "Invalid pull request state".into(),
            ));
        }
        Ok(ListPullRequestsResponse {
            pull_requests: list_linked(&db, req.task_id.trim(), state, req.watched_only)?,
        })
    }

    pub async fn link(
        &self,
        req: LinkTaskPullRequestRequest,
    ) -> Result<LinkTaskPullRequestResponse, HostError> {
        let command_id = require_text(&req.command_id, "A command ID is required")?;
        let task_id = require_text(&req.task_id, "A task ID is required")?;
        let repo_id = require_text(&req.workspace_repo_id, "Select a task repository")?;
        let input = require_text(&req.pull_request, "Enter a GitHub PR URL or number")?;
        let db = self.registry.open(&req.workspace_id)?;
        let payload_hash = hash_payload(&json!([task_id, repo_id, input]));
        if let Some(id) =
            db.with_conn(|conn| lookup_receipt(conn, command_id, LINK, &payload_hash))?
        {
            return Ok(LinkTaskPullRequestResponse {
                pull_request_id: serde_json::from_str(&id)?,
            });
        }
        let origin = db.with_conn(|conn| task_repo_origin(conn, task_id, repo_id))?;
        let repo = GitHubRepo::from_origin(&origin)?;
        let number = repo.parse_input(input)?;
        let _guard = self.lock(&req.workspace_id, repo_id, number).await;

        // Reuse a link before making a network request. The transaction below rechecks the
        // task, registered origin, and any existing owner after GitHub responds.
        let existing = db.with_conn(|conn| {
            let pr = find_pr(conn, &req.workspace_id, repo_id, number)?;
            validate_link_owner(pr.as_ref(), task_id)?;
            Ok(pr.filter(|pr| pr.task_id == task_id))
        })?;
        let snapshot = match existing {
            Some(_) => None,
            None => Some(
                self.fetch(&db, &repo, number)
                    .await
                    .map_err(HostError::FailedPrecondition)?,
            ),
        };

        let pull_request_id = db.with_tx_post_commit(
            |tx| {
                if let Some(id) = lookup_receipt(tx, command_id, LINK, &payload_hash)? {
                    return Ok((serde_json::from_str(&id)?, None));
                }
                if task_repo_origin(tx, task_id, repo_id)? != origin {
                    return Err(HostError::FailedPrecondition("The task repository origin changed. Try linking again.".into()));
                }
                let existing = find_pr(tx, &req.workspace_id, repo_id, number)?;
                validate_link_owner(existing.as_ref(), task_id)?;
                let (id, event) = if let Some(pr) = existing.as_ref().filter(|pr| pr.task_id == task_id) {
                    (pr.pull_request_id.clone(), None)
                } else {
                    let snapshot = snapshot.as_ref().ok_or_else(|| {
                        HostError::FailedPrecondition("The PR link changed. Try linking again.".into())
                    })?;
                    let id = existing.map(|pr| pr.pull_request_id)
                        .unwrap_or_else(|| format!("pr-{}", Uuid::new_v4()));
                    tx.execute(
                        "INSERT INTO pull_requests (
                            pull_request_id, workspace_repo_id, pr_number, task_id, title, author, state,
                            base_ref, head_ref, base_oid, head_oid, checks_json, synced_at_ms, url
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
                         ON CONFLICT(pull_request_id) DO UPDATE SET
                            task_id = excluded.task_id, title = excluded.title, author = excluded.author,
                            state = excluded.state, base_ref = excluded.base_ref, head_ref = excluded.head_ref,
                            base_oid = excluded.base_oid, head_oid = excluded.head_oid, checks_json = excluded.checks_json,
                            synced_at_ms = excluded.synced_at_ms, url = excluded.url, refresh_error = ''",
                        params![id, repo_id, number, task_id, snapshot.title, snapshot.author, snapshot.state,
                            snapshot.base_ref, snapshot.head_ref, snapshot.base_oid, snapshot.head_oid,
                            snapshot.checks_json, now_ms(), snapshot.url],
                    )?;
                    let event = pr_event(tx, &req.workspace_id, task_id, &id, "pull_request_linked")?;
                    (id, Some(event))
                };
                insert_receipt(tx, command_id, LINK, &payload_hash, &serde_json::to_string(&id)?)?;
                Ok((id, event))
            },
            |(_, event)| self.publish(&req.workspace_id, event.as_ref()),
        )?.0;
        Ok(LinkTaskPullRequestResponse { pull_request_id })
    }

    pub async fn unlink(
        &self,
        req: UnlinkTaskPullRequestRequest,
    ) -> Result<UnlinkTaskPullRequestResponse, HostError> {
        let command_id = require_text(&req.command_id, "A command ID is required")?;
        let task_id = require_text(&req.task_id, "A task ID is required")?;
        let id = require_text(&req.pull_request_id, "A pull request ID is required")?;
        let db = self.registry.open(&req.workspace_id)?;
        let payload_hash = hash_payload(&json!([task_id, id]));
        if let Some(result) =
            db.with_conn(|conn| lookup_receipt(conn, command_id, UNLINK, &payload_hash))?
        {
            return Ok(UnlinkTaskPullRequestResponse {
                unlinked: result == "true",
            });
        }
        let (repo, number) =
            db.with_conn(|conn| {
                conn.query_row(
                "SELECT workspace_repo_id, pr_number FROM pull_requests WHERE pull_request_id = ?1",
                [id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            ).optional()?.ok_or_else(|| HostError::NotFound("Pull request not found".into()))
            })?;
        let _guard = self.lock(&req.workspace_id, &repo, number).await;
        let (unlinked, _) = db.with_tx_post_commit(
            |tx| {
                if let Some(result) = lookup_receipt(tx, command_id, UNLINK, &payload_hash)? {
                    return Ok((result == "true", None));
                }
                let pr = find_pr(tx, &req.workspace_id, &repo, number)?;
                validate_link_owner(pr.as_ref(), task_id)?;
                let unlinked = tx.execute(
                    "UPDATE pull_requests SET task_id = NULL, refresh_error = ''
                     WHERE pull_request_id = ?1 AND task_id = ?2",
                    params![id, task_id],
                )? != 0;
                insert_receipt(
                    tx,
                    command_id,
                    UNLINK,
                    &payload_hash,
                    if unlinked { "true" } else { "false" },
                )?;
                let event = if unlinked {
                    Some(pr_event(
                        tx,
                        &req.workspace_id,
                        task_id,
                        id,
                        "pull_request_unlinked",
                    )?)
                } else {
                    None
                };
                Ok((unlinked, event))
            },
            |(_, event)| self.publish(&req.workspace_id, event.as_ref()),
        )?;
        Ok(UnlinkTaskPullRequestResponse { unlinked })
    }

    pub async fn sync(
        &self,
        req: SyncPullRequestsRequest,
    ) -> Result<SyncPullRequestsResponse, HostError> {
        let db = self.registry.open(&req.workspace_id)?;
        let task_id = req.task_id.trim();
        for pr in list_linked(&db, task_id, "", false)? {
            self.refresh(&db, pr).await?;
        }
        Ok(SyncPullRequestsResponse {
            pull_requests: list_linked(&db, task_id, "", false)?,
        })
    }

    async fn refresh(&self, db: &WorkspaceDb, pr: PullRequestRecord) -> Result<(), HostError> {
        let _guard = self
            .lock(db.workspace_id(), &pr.workspace_repo_id, pr.pr_number)
            .await;
        let origin = db.with_conn(|conn| {
            let Some(current) =
                find_pr(conn, db.workspace_id(), &pr.workspace_repo_id, pr.pr_number)?
            else {
                return Ok(None);
            };
            if current.pull_request_id != pr.pull_request_id || current.task_id != pr.task_id {
                return Ok(None);
            }
            registered_origin(conn, &pr.workspace_repo_id).map(Some)
        })?;
        let Some(origin) = origin else {
            return Ok(());
        };
        let snapshot = match origin.as_deref().map(GitHubRepo::from_origin) {
            Some(Ok(repo)) => self.fetch(db, &repo, pr.pr_number).await,
            Some(Err(error)) => Err(error.to_string()),
            None => Err("The repository is no longer registered in this workspace".into()),
        };

        db.with_tx_post_commit(
            |tx| {
                let active_origin = registered_origin(tx, &pr.workspace_repo_id)?;
                let changed = match snapshot {
                    Ok(snapshot) if active_origin == origin => tx.execute(
                        "UPDATE pull_requests
                         SET title = ?1, author = ?2, state = ?3, base_ref = ?4, head_ref = ?5, base_oid = ?6,
                             head_oid = ?7, checks_json = ?8, synced_at_ms = ?9, url = ?10, refresh_error = ''
                         WHERE pull_request_id = ?11 AND task_id = ?12",
                        params![snapshot.title, snapshot.author, snapshot.state, snapshot.base_ref,
                            snapshot.head_ref, snapshot.base_oid, snapshot.head_oid, snapshot.checks_json,
                            now_ms(), snapshot.url, pr.pull_request_id, pr.task_id],
                    )?,
                    result => {
                        let message = result.err().unwrap_or_else(|| "The registered repository changed during refresh".into());
                        tx.execute(
                            "UPDATE pull_requests SET refresh_error = ?1
                             WHERE pull_request_id = ?2 AND task_id = ?3 AND refresh_error != ?1",
                            params![message, pr.pull_request_id, pr.task_id],
                        )?
                    }
                };
                if changed == 0 {
                    return Ok(None);
                }
                Ok(Some(pr_event(tx, db.workspace_id(), &pr.task_id, &pr.pull_request_id, "pull_request_refreshed")?))
            },
            |event| self.publish(db.workspace_id(), event.as_ref()),
        )?;
        Ok(())
    }

    async fn lock(&self, workspace: &str, repo: &str, number: i64) -> OwnedMutexGuard<()> {
        let lock = {
            let mut locks = self.locks.lock().expect("pull request locks");
            locks.retain(|_, lock| lock.strong_count() != 0);
            let key = (workspace.to_owned(), repo.to_owned(), number);
            if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
                lock
            } else {
                let lock = Arc::new(tokio::sync::Mutex::new(()));
                locks.insert(key, Arc::downgrade(&lock));
                lock
            }
        };
        lock.lock_owned().await
    }

    async fn fetch(
        &self,
        db: &WorkspaceDb,
        repo: &GitHubRepo,
        number: i64,
    ) -> Result<Snapshot, String> {
        let profile_id = db
            .profile_id()
            .map_err(|error| error.to_string())?
            .ok_or("This workspace has no Profile")?;
        let profile = self
            .profiles
            .get(&profile_id)
            .map_err(|error| error.to_string())?;
        let config_dir = Path::new(&profile.gh_config_dir);
        if !config_dir.is_absolute() {
            return Err("Set an absolute GitHub Config Dir in the workspace Profile and sign in with GitHub CLI".into());
        }
        fetch_pr(self.registry.data_root(), config_dir, repo, number).await
    }

    fn publish(&self, workspace: &str, event: Option<&EventEnvelope>) -> Result<(), HostError> {
        if let Some(event) = event {
            self.events.publish_workspace(workspace, event.clone());
        }
        Ok(())
    }
}

fn pr_event(
    tx: &Transaction<'_>,
    workspace: &str,
    task: &str,
    pr: &str,
    kind: &str,
) -> Result<EventEnvelope, HostError> {
    append_stream_event(
        tx,
        &format!("workspace:{workspace}"),
        kind,
        &json!({
            "task_id": task, "pull_request_id": pr,
        }),
    )
}

fn validate_link_owner(pr: Option<&PullRequestRecord>, task_id: &str) -> Result<(), HostError> {
    if pr.is_some_and(|pr| !pr.task_id.is_empty() && pr.task_id != task_id) {
        return Err(HostError::FailedPrecondition(
            "This PR is linked to another task. Unlink it from that task first.".into(),
        ));
    }
    Ok(())
}

fn registered_origin(conn: &Connection, repo: &str) -> Result<Option<String>, HostError> {
    Ok(conn.query_row(
        "SELECT clone_url FROM workspace_repos WHERE workspace_repo_id = ?1 AND removed_at_ms IS NULL",
        [repo],
        |row| row.get(0),
    ).optional()?)
}

fn task_repo_origin(conn: &Connection, task: &str, repo: &str) -> Result<String, HostError> {
    conn.query_row(
        "SELECT wr.clone_url FROM task_repos tr JOIN workspace_repos wr USING (workspace_repo_id)
         JOIN tasks t USING (task_id)
         WHERE tr.task_id = ?1 AND tr.workspace_repo_id = ?2 AND wr.removed_at_ms IS NULL
         AND t.cleanup_phase = 'active'",
        params![task, repo],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| {
        HostError::FailedPrecondition(
            "Select a registered repository belonging to an active task".into(),
        )
    })
}

fn find_pr(
    conn: &Connection,
    workspace: &str,
    repo: &str,
    number: i64,
) -> Result<Option<PullRequestRecord>, HostError> {
    Ok(conn.query_row(
        &format!("SELECT {PR_COLUMNS} FROM pull_requests WHERE workspace_repo_id = ?1 AND pr_number = ?2"),
        params![repo, number],
        |row| decode_pr(workspace, row),
    ).optional()?)
}

fn list_linked(
    db: &WorkspaceDb,
    task: &str,
    state: &str,
    watched_only: bool,
) -> Result<Vec<PullRequestRecord>, HostError> {
    db.with_conn(|conn| {
        let mut stmt = conn.prepare(&format!(
            "SELECT {PR_COLUMNS} FROM pull_requests
             WHERE task_id IS NOT NULL AND (?1 = '' OR task_id = ?1) AND (?2 = '' OR state = ?2)
             AND (?3 = 0 OR watched = 1) ORDER BY workspace_repo_id, pr_number"
        ))?;
        let records = stmt.query_map(params![task, state, watched_only], |row| {
            decode_pr(db.workspace_id(), row)
        })?;
        Ok(records.collect::<Result<_, _>>()?)
    })
}

fn decode_pr(workspace: &str, row: &Row<'_>) -> rusqlite::Result<PullRequestRecord> {
    Ok(PullRequestRecord {
        pull_request_id: row.get(0)?,
        workspace_id: workspace.to_owned(),
        workspace_repo_id: row.get(1)?,
        pr_number: row.get(2)?,
        title: row.get(3)?,
        author: row.get(4)?,
        state: row.get(5)?,
        base_ref: row.get(6)?,
        head_ref: row.get(7)?,
        base_oid: row.get(8)?,
        head_oid: row.get(9)?,
        watched: row.get(10)?,
        task_id: row.get::<_, Option<String>>(11)?.unwrap_or_default(),
        checks_json: row.get(12)?,
        synced_at_ms: row.get(13)?,
        url: row.get(14)?,
        refresh_error: row.get(15)?,
    })
}

#[derive(PartialEq, Eq)]
struct GitHubRepo(String);

impl GitHubRepo {
    fn from_origin(origin: &str) -> Result<Self, HostError> {
        let path = if let Some((scheme, rest)) = origin.split_once("://") {
            rest.split_once('/').and_then(|(host, path)| {
                let allowed = match scheme {
                    "https" | "git" => host.eq_ignore_ascii_case("github.com"),
                    "ssh" => {
                        host.eq_ignore_ascii_case("git@github.com")
                            || host.eq_ignore_ascii_case("git@ssh.github.com:443")
                    }
                    _ => false,
                };
                allowed.then_some(path)
            })
        } else {
            origin.split_once(':').and_then(|(host, path)| {
                host.eq_ignore_ascii_case("git@github.com").then_some(path)
            })
        };
        path.and_then(|path| {
            let path = path.trim_end_matches('/');
            Self::parse_repo(path.strip_suffix(".git").unwrap_or(path))
        })
        .ok_or_else(|| {
            HostError::FailedPrecondition(
                "This repository needs a github.com origin to link a PR".into(),
            )
        })
    }

    fn parse_repo(path: &str) -> Option<Self> {
        let (owner, repo) = path.split_once('/')?;
        let valid = |name: &str| {
            !name.is_empty()
                && !matches!(name, "." | "..")
                && name
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        };
        (valid(owner) && valid(repo)).then(|| Self(path.to_ascii_lowercase()))
    }

    fn parse_input(&self, input: &str) -> Result<i64, HostError> {
        if let Some(number) = positive_number(input) {
            return Ok(number);
        }
        let (repo, number) = Self::parse_url(input).ok_or_else(|| {
            HostError::InvalidArgument(
                "Enter a github.com pull request URL or a positive PR number".into(),
            )
        })?;
        if &repo != self {
            return Err(HostError::InvalidArgument(
                "The PR URL does not match this task repository's GitHub origin".into(),
            ));
        }
        Ok(number)
    }

    fn parse_url(url: &str) -> Option<(Self, i64)> {
        let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
        if !host.eq_ignore_ascii_case("github.com") {
            return None;
        }
        let path = path.split(['?', '#']).next()?.trim_end_matches('/');
        let (repo, number) = path.split_once("/pull/")?;
        Some((Self::parse_repo(repo)?, positive_number(number)?))
    }
}

fn positive_number(input: &str) -> Option<i64> {
    input
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| input.parse::<i64>().ok())
        .flatten()
        .filter(|number| *number > 0)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GhPullRequest {
    number: i64,
    url: String,
    title: String,
    author: Option<GhAuthor>,
    state: String,
    base_ref_name: String,
    head_ref_name: String,
    base_ref_oid: String,
    head_ref_oid: String,
    status_check_rollup: Option<Vec<GhCheck>>,
}

#[derive(Deserialize)]
struct GhAuthor {
    #[serde(default)]
    login: String,
}

#[derive(Deserialize)]
#[serde(tag = "__typename")]
enum GhCheck {
    CheckRun {
        name: String,
        status: String,
        conclusion: String,
        #[serde(rename = "workflowName", default)]
        workflow_name: String,
    },
    StatusContext {
        context: String,
        state: String,
    },
}

#[derive(Serialize)]
struct Check {
    name: String,
    status: &'static str,
}

impl From<GhCheck> for Check {
    fn from(check: GhCheck) -> Self {
        match check {
            GhCheck::CheckRun {
                name,
                status,
                conclusion,
                workflow_name,
            } => {
                let status = match (status.as_str(), conclusion.as_str()) {
                    ("COMPLETED", "SUCCESS" | "NEUTRAL" | "SKIPPED") => "passed",
                    ("COMPLETED", _) => "failed",
                    _ => "pending",
                };
                let name = if workflow_name.is_empty() {
                    name
                } else {
                    format!("{workflow_name} / {name}")
                };
                Self { name, status }
            }
            GhCheck::StatusContext { context, state } => {
                let status = match state.as_str() {
                    "SUCCESS" => "passed",
                    "ERROR" | "FAILURE" => "failed",
                    _ => "pending",
                };
                Self {
                    name: context,
                    status,
                }
            }
        }
    }
}

struct Snapshot {
    url: String,
    title: String,
    author: String,
    state: String,
    base_ref: String,
    head_ref: String,
    base_oid: String,
    head_oid: String,
    checks_json: String,
}

async fn fetch_pr(
    cwd: &Path,
    config_dir: &Path,
    repo: &GitHubRepo,
    number: i64,
) -> Result<Snapshot, String> {
    let binary = find_gh().ok_or("GitHub CLI (gh) was not found. Install it and try again.")?;
    let mut command = Command::new(binary);
    command
        .args([
            "pr",
            "view",
            &number.to_string(),
            "--repo",
            &format!("github.com/{}", repo.0),
            "--json",
            PR_FIELDS,
        ])
        .current_dir(cwd)
        .env_clear()
        .env("GH_CONFIG_DIR", config_dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("GH_NO_EXTENSION_UPDATE_NOTIFIER", "1")
        .env("GH_TELEMETRY", "0")
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in ["HOME", "PATH"] {
        if let Some(value) = env::var_os(name) {
            command.env(name, value);
        }
    }
    let mut child = command.spawn().map_err(|_| "Could not start GitHub CLI")?;
    let stdout = child.stdout.take().expect("piped GitHub stdout");
    let stderr = child.stderr.take().expect("piped GitHub stderr");
    let (status, output, diagnostics) = timeout(Duration::from_secs(20), async {
        tokio::try_join!(
            child.wait(),
            read_prefix(stdout, MAX_GH_OUTPUT + 1),
            read_prefix(stderr, 8192)
        )
    })
    .await
    .map_err(|_| "GitHub did not respond in time")?
    .map_err(|_| "Could not read the GitHub CLI response")?;
    if output.len() > MAX_GH_OUTPUT {
        return Err("The GitHub response exceeded the supported size".into());
    }
    if !status.success() {
        return Err(gh_error(status.code(), &diagnostics).into());
    }
    let pr: GhPullRequest = serde_json::from_slice(&output)
        .map_err(|_| "GitHub CLI returned an unexpected PR response")?;
    if pr.number != number
        || !GitHubRepo::parse_url(&pr.url)
            .is_some_and(|(target, found)| &target == repo && found == number)
    {
        return Err(
            "GitHub CLI returned a PR from a different repository or with a different number"
                .into(),
        );
    }
    let state = match pr.state.as_str() {
        "OPEN" => "open",
        "CLOSED" => "closed",
        "MERGED" => "merged",
        _ => return Err("GitHub CLI returned an unexpected PR state".into()),
    };
    if pr.head_ref_oid.is_empty() || pr.base_ref_oid.is_empty() {
        return Err("GitHub CLI returned a PR without its base or head commit".into());
    }
    let checks: Vec<_> = pr
        .status_check_rollup
        .unwrap_or_default()
        .into_iter()
        .map(Check::from)
        .collect();
    Ok(Snapshot {
        url: format!("https://github.com/{}/pull/{number}", repo.0),
        title: pr.title,
        author: pr.author.map(|author| author.login).unwrap_or_default(),
        state: state.into(),
        base_ref: pr.base_ref_name,
        head_ref: pr.head_ref_name,
        base_oid: pr.base_ref_oid,
        head_oid: pr.head_ref_oid,
        checks_json: serde_json::to_string(&checks).map_err(|_| "Could not encode PR checks")?,
    })
}

async fn read_prefix(reader: impl AsyncRead + Unpin, limit: usize) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    reader.take(limit as u64).read_to_end(&mut output).await?;
    Ok(output)
}

fn find_gh() -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let home = env::var_os("HOME").map(PathBuf::from);
    env::split_paths(&path)
        .chain(home.into_iter().flat_map(|home| {
            [
                home.join(".local/bin"),
                home.join(".local/share/mise/shims"),
            ]
        }))
        .chain([
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/usr/local/bin"),
        ])
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("gh"))
        .find(|path| {
            path.metadata()
                .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        })
}

fn gh_error(code: Option<i32>, stderr: &[u8]) -> &'static str {
    let message = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if message.contains("rate limit") || message.contains("http 429") {
        "GitHub rate limited this request. Try again later."
    } else if code == Some(4) || message.contains("gh auth login") || message.contains("http 401") {
        "The workspace Profile is not signed in to GitHub. Sign in with GitHub CLI and try again."
    } else if message.contains("could not resolve to a pullrequest")
        || message.contains("not found")
        || message.contains("http 404")
    {
        "This pull request is unavailable to the workspace Profile. Check the PR number and account access."
    } else {
        "Could not read the pull request from GitHub. Check the connection and the workspace Profile's GitHub access."
    }
}
