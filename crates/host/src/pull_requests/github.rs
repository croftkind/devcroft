use super::*;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};

// Only RFC 3986 unreserved bytes may appear literally inside a URL component.
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

fn open_pr_endpoint(slug: &str, head: &str, base: &str) -> Option<String> {
    let (owner, _) = slug.split_once('/')?;
    Some(format!(
        "repos/{slug}/pulls?head={owner}:{}&base={}&state=open",
        utf8_percent_encode(head, COMPONENT),
        utf8_percent_encode(base, COMPONENT),
    ))
}

fn delete_branch_endpoint(slug: &str, head_ref: &str) -> Option<String> {
    if matches!(head_ref, "" | "." | "..") {
        return None;
    }
    Some(format!(
        "repos/{slug}/git/refs/heads/{}",
        utf8_percent_encode(head_ref, COMPONENT)
    ))
}

pub(super) fn snapshot_from_gh(
    repo: &GitHubRepo,
    pr: GhPullRequest,
    viewer: Option<&str>,
) -> Result<Snapshot, String> {
    let state = match pr.state.as_str() {
        "OPEN" => "open",
        "CLOSED" => "closed",
        "MERGED" => "merged",
        _ => return Err("GitHub CLI returned an unexpected PR state".into()),
    };
    if pr.head_ref_oid.is_empty() || pr.base_ref_oid.is_empty() {
        return Err("GitHub CLI returned a PR without its base or head commit".into());
    }
    let author = pr.author.map(|a| a.login).unwrap_or_default();
    let review_requested = viewer.is_some_and(|v| {
        pr.review_requests.iter().any(|r| {
            r.get("login")
                .and_then(Value::as_str)
                .is_some_and(|l| l.eq_ignore_ascii_case(v))
        })
    });
    let participating = viewer.is_some_and(|v| {
        author.eq_ignore_ascii_case(v)
            || pr.assignees.iter().any(|a| a.login.eq_ignore_ascii_case(v))
            || review_requested
            || pr.reviews.iter().any(|r| {
                r.pointer("/author/login")
                    .and_then(Value::as_str)
                    .is_some_and(|l| l.eq_ignore_ascii_case(v))
            })
            || pr.comments.iter().any(|c| {
                c.pointer("/author/login")
                    .and_then(Value::as_str)
                    .is_some_and(|l| l.eq_ignore_ascii_case(v))
            })
    });
    let labels: Vec<String> = pr
        .labels
        .into_iter()
        .map(|l| l.name)
        .filter(|n| !n.is_empty())
        .collect();
    let checks: Vec<_> = pr
        .status_check_rollup
        .unwrap_or_default()
        .into_iter()
        .map(Check::from)
        .collect();
    Ok(Snapshot {
        is_cross_repository: pr.is_cross_repository,
        number: pr.number,
        url: repo.pr_url(pr.number),
        title: pr.title,
        body: pr.body,
        authored_by_me: viewer.map(|v| author.eq_ignore_ascii_case(v)),
        additions: pr.additions,
        deletions: pr.deletions,
        unresolved_threads: None,
        author,
        state: state.into(),
        is_draft: pr.is_draft,
        review_decision: pr.review_decision,
        participating,
        review_requested,
        labels,
        base_ref: pr.base_ref_name,
        head_ref: pr.head_ref_name,
        base_oid: pr.base_ref_oid,
        head_oid: pr.head_ref_oid,
        checks_json: serde_json::to_string(&checks).map_err(|_| "Could not encode PR checks")?,
        review_count: pr.reviews.len(),
    })
}

pub(super) async fn fetch_pr(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    number: i64,
    viewer: Option<&str>,
) -> Result<Snapshot, String> {
    let repo_arg = repo.repo_arg();
    let output = run_gh_read(
        cwd,
        gh,
        &[
            "pr",
            "view",
            &number.to_string(),
            "--repo",
            &repo_arg,
            "--json",
            PR_FIELDS,
        ],
        MAX_GH_OUTPUT,
    )
    .await?;
    let pr: GhPullRequest = serde_json::from_slice(&output)
        .map_err(|_| "GitHub CLI returned an unexpected PR response")?;
    if pr.number != number
        || !GitHubRepo::parse_url(&pr.url, &repo.host)
            .is_some_and(|(target, found)| &target == repo && found == number)
    {
        return Err(
            "GitHub CLI returned a PR from a different repository or with a different number"
                .into(),
        );
    }
    let mut snapshot = snapshot_from_gh(repo, pr, viewer)?;
    hydrate_thread_counts(cwd, gh, repo, std::slice::from_mut(&mut snapshot)).await;
    Ok(snapshot)
}

// Batch the first page across the repository. Only unusually long discussions
// need another request. Leave the last successful count intact on API failure.
pub(super) async fn hydrate_thread_counts(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    snapshots: &mut [Snapshot],
) {
    let Some((owner, name)) = repo.slug.split_once('/') else {
        return;
    };
    let mut pending = Vec::new();
    for (i, pr) in snapshots.iter_mut().enumerate() {
        if pr.review_count == 0 {
            pr.unresolved_threads = Some(0);
        } else {
            pending.push((i, None::<String>, 0_i64));
        }
    }
    while !pending.is_empty() {
        let mut query = String::from(
            "query($owner:String!, $name:String!) { repository(owner:$owner, name:$name) {",
        );
        for (i, cursor, _) in &pending {
            let number = snapshots[*i].number;
            let after = json!(cursor);
            query.push_str(&format!(
                "p{i}:pullRequest(number:{number}) {{
                reviewThreads(first:100, after:{after}) {{
                    nodes {{ isResolved }} pageInfo {{ hasNextPage endCursor }}
                }}
            }}"
            ));
        }
        query.push_str("}}");
        let Ok(page) = run_gh_write_json(
            cwd,
            gh,
            "graphql",
            &json!({
                "query": query, "variables": {"owner": owner, "name": name}
            }),
        )
        .await
        else {
            return;
        };
        pending.retain_mut(|(i, cursor, count)| {
            let threads = &page["data"]["repository"][format!("p{i}")]["reviewThreads"];
            let Some(nodes) = threads["nodes"].as_array() else {
                return false;
            };
            *count += nodes.iter().filter(|n| n["isResolved"] == false).count() as i64;
            let info = &threads["pageInfo"];
            if info["hasNextPage"] == false {
                snapshots[*i].unresolved_threads = Some(*count);
                return false;
            }
            let Some(next) = info["endCursor"].as_str() else {
                return false;
            };
            if cursor.as_deref() == Some(next) {
                return false;
            }
            *cursor = Some(next.to_owned());
            true
        });
    }
}

pub(super) async fn run_gh_read(
    cwd: &Path,
    gh: &GitHubCli,
    args: &[&str],
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut command = gh
        .read_command(cwd, args)
        .await
        .map_err(|error| error.to_string())?;
    let mut child = command.spawn().map_err(|_| "Could not start GitHub CLI")?;
    let stdout = child.stdout.take().expect("piped GitHub stdout");
    let stderr = child.stderr.take().expect("piped GitHub stderr");
    let (status, output, diagnostics) = timeout(Duration::from_secs(20), async {
        tokio::try_join!(
            child.wait(),
            read_prefix(stdout, max_bytes + 1),
            read_prefix(stderr, 8192)
        )
    })
    .await
    .map_err(|_| "GitHub did not respond in time")?
    .map_err(|_| "Could not read the GitHub CLI response")?;
    if output.len() > max_bytes {
        return Err("The GitHub response exceeded the supported size".into());
    }
    if !status.success() {
        return Err(gh_error(status.code(), &diagnostics).into());
    }
    Ok(output)
}

pub(super) async fn run_gh_write_json(
    cwd: &Path,
    gh: &GitHubCli,
    endpoint: &str,
    payload: &Value,
) -> Result<Value, String> {
    run_gh_api_json(cwd, gh, "POST", endpoint, payload).await
}

pub(super) async fn run_gh_api_json(
    cwd: &Path,
    gh: &GitHubCli,
    method: &str,
    endpoint: &str,
    payload: &Value,
) -> Result<Value, String> {
    let mut command = gh
        .write_command(
            cwd,
            &[
                "api",
                "--hostname",
                gh.host(),
                "--method",
                method,
                endpoint,
                "--input",
                "-",
            ],
        )
        .await
        .map_err(|error| error.to_string())?;
    let mut child = command.spawn().map_err(|_| "Could not start GitHub CLI")?;
    let mut stdin = child.stdin.take().expect("piped GitHub stdin");
    let body_bytes = serde_json::to_vec(payload).map_err(|_| "Could not encode GitHub payload")?;
    let stdout = child.stdout.take().expect("piped GitHub stdout");
    let stderr = child.stderr.take().expect("piped GitHub stderr");
    let ((), status, output, diagnostics) = timeout(Duration::from_secs(20), async {
        tokio::try_join!(
            async move { stdin.write_all(&body_bytes).await },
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
    if output.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(json!({}));
    }
    serde_json::from_slice(&output).map_err(|_| "GitHub CLI returned invalid JSON response".into())
}

pub(super) fn graphql_error_message(resp: &Value) -> Option<String> {
    let errors = resp.get("errors")?.as_array()?;
    let msgs: Vec<&str> = errors
        .iter()
        .filter_map(|e| e.get("message").and_then(Value::as_str))
        .filter(|s| !s.trim().is_empty())
        .collect();
    if msgs.is_empty() {
        None
    } else {
        Some(msgs.join("; "))
    }
}

pub(super) async fn find_open_pr_for_head_and_base(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    head: &str,
    base: &str,
) -> Option<Value> {
    let ep = open_pr_endpoint(&repo.slug, head, base)?;
    let out = run_gh_read(
        cwd,
        gh,
        &["api", &ep, "--hostname", gh.host()],
        MAX_GH_OUTPUT,
    )
    .await
    .ok()?;
    let arr: Vec<Value> = serde_json::from_slice(&out).ok()?;
    arr.into_iter().find(|v| {
        v.pointer("/head/ref").and_then(Value::as_str) == Some(head)
            && v.pointer("/base/ref").and_then(Value::as_str) == Some(base)
    })
}

pub(super) fn snapshot_from_rest_pr(
    v: &Value,
    number: i64,
    fallback_title: &str,
    fallback_body: &str,
    fallback_head: &str,
    fallback_base: &str,
    fallback_draft: bool,
) -> Snapshot {
    let state = match v["state"]
        .as_str()
        .unwrap_or("open")
        .to_ascii_lowercase()
        .as_str()
    {
        "merged" => "merged".to_owned(),
        "closed" => {
            if v["merged_at"].as_str().is_some() {
                "merged".to_owned()
            } else {
                "closed".to_owned()
            }
        }
        _ => "open".to_owned(),
    };
    Snapshot {
        is_cross_repository: true,
        number,
        url: v["html_url"].as_str().unwrap_or_default().to_owned(),
        title: v["title"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(fallback_title)
            .to_owned(),
        body: v["body"].as_str().unwrap_or(fallback_body).to_owned(),
        author: v
            .pointer("/user/login")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        state,
        is_draft: v["draft"].as_bool().unwrap_or(fallback_draft),
        review_decision: String::new(),
        participating: true,
        authored_by_me: Some(true),
        additions: v["additions"].as_i64().unwrap_or_default(),
        deletions: v["deletions"].as_i64().unwrap_or_default(),
        unresolved_threads: None,
        review_requested: false,
        labels: Vec::new(),
        base_ref: v
            .pointer("/base/ref")
            .and_then(Value::as_str)
            .unwrap_or(fallback_base)
            .to_owned(),
        head_ref: v
            .pointer("/head/ref")
            .and_then(Value::as_str)
            .unwrap_or(fallback_head)
            .to_owned(),
        base_oid: v
            .pointer("/base/sha")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        head_oid: v
            .pointer("/head/sha")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        checks_json: "[]".to_owned(),
        review_count: 0,
    }
}

pub(super) async fn fetch_pr_head_delete_target(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    number: i64,
) -> Option<String> {
    let ep = format!("repos/{}/pulls/{number}", repo.slug);
    let out = run_gh_read(
        cwd,
        gh,
        &["api", &ep, "--hostname", gh.host()],
        MAX_GH_OUTPUT,
    )
    .await
    .ok()?;
    let v: Value = serde_json::from_slice(&out).ok()?;
    let head_repo = v.pointer("/head/repo/full_name")?.as_str()?;
    let slug = GitHubRepo::parse_repo(head_repo, gh.host())?.slug;
    delete_branch_endpoint(&slug, v.pointer("/head/ref")?.as_str()?)
}

pub(super) async fn fetch_pr_review_thread_meta(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    number: i64,
) -> Result<HashMap<String, (String, bool, bool)>, String> {
    let mut map = HashMap::new();
    let Some((owner, name)) = repo.slug.split_once('/') else {
        return Err("Invalid repository slug".into());
    };
    let query = "query($owner: String!, $name: String!, $number: Int!) {
        repository(owner: $owner, name: $name) {
            pullRequest(number: $number) {
                reviewThreads(first: 100) {
                    nodes {
                        id
                        isResolved
                        isOutdated
                        comments(first: 100) {
                            nodes { databaseId }
                        }
                    }
                }
            }
        }
    }";
    let resp = run_gh_write_json(
        cwd,
        gh,
        "graphql",
        &json!({
            "query": query,
            "variables": { "owner": owner, "name": name, "number": number }
        }),
    )
    .await?;
    if let Some(error) = graphql_error_message(&resp) {
        return Err(error);
    }
    let Some(nodes) = resp
        .pointer("/data/repository/pullRequest/reviewThreads/nodes")
        .and_then(Value::as_array)
    else {
        return Err("Missing GitHub review thread data".into());
    };
    for thread in nodes {
        let thread_id = thread["id"].as_str().unwrap_or_default().to_owned();
        if thread_id.is_empty() {
            continue;
        }
        let resolved = thread["isResolved"].as_bool().unwrap_or(false);
        let outdated = thread["isOutdated"].as_bool().unwrap_or(false);
        if let Some(comments) = thread.pointer("/comments/nodes").and_then(Value::as_array) {
            for c in comments {
                let cid = json_id(&c["databaseId"]);
                if !cid.is_empty() {
                    map.insert(cid, (thread_id.clone(), resolved, outdated));
                }
            }
        }
    }
    Ok(map)
}

pub(super) async fn fetch_pr_review_comments_raw(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    number: i64,
) -> Result<Vec<RawReviewComment>, String> {
    let endpoint = format!("repos/{}/pulls/{number}/comments", repo.slug);
    let out = run_gh_read(
        cwd,
        gh,
        &["api", &endpoint, "--hostname", gh.host()],
        MAX_GH_OUTPUT,
    )
    .await?;
    let arr: Vec<Value> =
        serde_json::from_slice(&out).map_err(|_| "Invalid GitHub review comments")?;
    Ok(arr
        .into_iter()
        .map(|v| RawReviewComment {
            comment_id: json_id(&v["id"]),
            review_id: json_id(&v["pull_request_review_id"]),
            author: v
                .pointer("/user/login")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            path: v["path"].as_str().unwrap_or_default().to_owned(),
            line: v["line"]
                .as_i64()
                .or_else(|| v["original_line"].as_i64())
                .unwrap_or(0) as i32,
            side: v["side"].as_str().unwrap_or("RIGHT").to_owned(),
            body: v["body"].as_str().unwrap_or_default().to_owned(),
            created_at_ms: parse_iso_ms(v["created_at"].as_str()),
            url: v["html_url"].as_str().unwrap_or_default().to_owned(),
        })
        .collect())
}

pub(super) async fn fetch_pr_comments(
    cwd: &Path,
    gh: &GitHubCli,
    repo: &GitHubRepo,
    number: i64,
) -> Result<Vec<PrGitHubComment>, String> {
    let issue_ep = format!("repos/{}/issues/{number}/comments", repo.slug);
    let reviews_ep = format!("repos/{}/pulls/{number}/reviews", repo.slug);
    let issue_args = ["api", &issue_ep, "--hostname", gh.host()];
    let reviews_args = ["api", &reviews_ep, "--hostname", gh.host()];
    let (issue_res, reviews_res, raw_res, thread_meta) = tokio::join!(
        run_gh_read(cwd, gh, &issue_args, MAX_GH_OUTPUT),
        run_gh_read(cwd, gh, &reviews_args, MAX_GH_OUTPUT),
        fetch_pr_review_comments_raw(cwd, gh, repo, number),
        fetch_pr_review_thread_meta(cwd, gh, repo, number),
    );

    let mut all = Vec::new();

    for v in serde_json::from_slice::<Vec<Value>>(&issue_res?)
        .map_err(|_| "Invalid GitHub issue comments")?
    {
        all.push(PrGitHubComment {
            comment_id: json_id(&v["id"]),
            review_id: String::new(),
            thread_id: String::new(),
            author: v
                .pointer("/user/login")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            kind: "issue_comment".to_owned(),
            state: String::new(),
            file_path: String::new(),
            line: 0,
            side: String::new(),
            body: v["body"].as_str().unwrap_or_default().to_owned(),
            created_at_ms: parse_iso_ms(v["created_at"].as_str()),
            url: v["html_url"].as_str().unwrap_or_default().to_owned(),
            outdated: false,
            resolved: false,
        });
    }

    for v in
        serde_json::from_slice::<Vec<Value>>(&reviews_res?).map_err(|_| "Invalid GitHub reviews")?
    {
        let body = v["body"].as_str().unwrap_or_default().to_owned();
        let state = v["state"].as_str().unwrap_or_default().to_owned();
        if body.trim().is_empty() && state.is_empty() {
            continue;
        }
        all.push(PrGitHubComment {
            comment_id: json_id(&v["id"]),
            review_id: json_id(&v["id"]),
            thread_id: String::new(),
            author: v
                .pointer("/user/login")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            kind: "review".to_owned(),
            state,
            file_path: String::new(),
            line: 0,
            side: String::new(),
            body,
            created_at_ms: parse_iso_ms(v["submitted_at"].as_str()),
            url: v["html_url"].as_str().unwrap_or_default().to_owned(),
            outdated: false,
            resolved: false,
        });
    }

    let thread_meta = thread_meta?;
    for c in raw_res? {
        let (thread_id, resolved, outdated) = thread_meta
            .get(&c.comment_id)
            .cloned()
            .unwrap_or_else(|| (String::new(), false, false));
        all.push(PrGitHubComment {
            comment_id: c.comment_id,
            review_id: c.review_id,
            thread_id,
            author: c.author,
            kind: "review_comment".to_owned(),
            state: String::new(),
            file_path: c.path,
            line: c.line,
            side: c.side,
            body: c.body,
            created_at_ms: c.created_at_ms,
            url: c.url,
            outdated,
            resolved,
        });
    }

    all.sort_by_key(|c| c.created_at_ms);
    Ok(all)
}

pub(super) fn json_id(v: &Value) -> String {
    v.as_i64()
        .map(|n| n.to_string())
        .or_else(|| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

pub(super) fn parse_iso_ms(raw: Option<&str>) -> i64 {
    let Some(s) = raw else { return 0 };
    // Minimal RFC3339 parser (`YYYY-MM-DDTHH:MM:SSZ`) without extra crates.
    let s = s.trim();
    if s.len() < 19 {
        return 0;
    }
    let y: i64 = s.get(0..4).and_then(|v| v.parse().ok()).unwrap_or(0);
    let m: i64 = s.get(5..7).and_then(|v| v.parse().ok()).unwrap_or(1);
    let d: i64 = s.get(8..10).and_then(|v| v.parse().ok()).unwrap_or(1);
    let hh: i64 = s.get(11..13).and_then(|v| v.parse().ok()).unwrap_or(0);
    let mm: i64 = s.get(14..16).and_then(|v| v.parse().ok()).unwrap_or(0);
    let ss: i64 = s.get(17..19).and_then(|v| v.parse().ok()).unwrap_or(0);
    if y < 1970 {
        return 0;
    }
    let days = days_from_civil(y, m, d);
    ((days * 86_400) + (hh * 3600) + (mm * 60) + ss) * 1000
}

pub(super) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub(super) async fn read_prefix(
    reader: impl AsyncRead + Unpin,
    limit: usize,
) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    reader.take(limit as u64).read_to_end(&mut output).await?;
    Ok(output)
}

pub(super) fn gh_error(code: Option<i32>, stderr: &[u8]) -> &'static str {
    let message = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if message.contains("rate limit") || message.contains("http 429") {
        "GitHub rate limited this request. Try again later."
    } else if code == Some(4) || message.contains("gh auth login") || message.contains("http 401") {
        "Sign in to GitHub for this workspace profile in Profiles & Providers, then try again."
    } else if message.contains("could not resolve to a pullrequest")
        || message.contains("not found")
        || message.contains("http 404")
    {
        "This pull request is unavailable to the workspace Profile. Check the PR number and account access."
    } else {
        "Could not read the pull request from GitHub. Check the connection and the workspace Profile's GitHub access."
    }
}

#[cfg(test)]
mod endpoint_tests {
    use super::*;

    #[tokio::test]
    async fn github_errors_and_oversized_responses_are_not_empty_successes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("gh");
        std::fs::write(&binary, r#"#!/bin/sh
case "$*" in
    *oversize*) cat >/dev/null; head -c 4194305 /dev/zero ;;
    *graphql*) cat >/dev/null; echo '{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[]}}}}}' ;;
    *issues*) echo 'rate limit' >&2; exit 1 ;;
    *) echo '[]' ;;
esac
"#).unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let gh = GitHubCli::for_profile(dir.path(), &Default::default())
            .unwrap()
            .with_gh_binary(Some(binary));
        let repo = GitHubRepo {
            host: gh.host().into(),
            slug: "org/repo".into(),
        };
        let error = fetch_pr_comments(dir.path(), &gh, &repo, 1)
            .await
            .unwrap_err();
        assert!(error.contains("rate limited"), "{error}");
        let error = run_gh_api_json(dir.path(), &gh, "POST", "oversize", &json!({}))
            .await
            .unwrap_err();
        assert!(error.contains("exceeded"), "{error}");
    }

    #[test]
    fn branch_names_cannot_change_github_paths_or_query_parameters() {
        assert_eq!(
            open_pr_endpoint("org/repo", "feature/a+b&state=all", "main#x?y=%2F").unwrap(),
            "repos/org/repo/pulls?head=org:feature%2Fa%2Bb%26state%3Dall&base=main%23x%3Fy%3D%252F&state=open"
        );
        assert_eq!(
            delete_branch_endpoint("fork/repo", "fix/é?#%2f").unwrap(),
            "repos/fork/repo/git/refs/heads/fix%2F%C3%A9%3F%23%252f"
        );
        for invalid in ["", ".", ".."] {
            assert!(delete_branch_endpoint("org/repo", invalid).is_none());
        }
    }
}
