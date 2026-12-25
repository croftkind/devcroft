use std::{fs, path::Path, process::Command, time::Instant};

use anyhow::{Result, ensure};
use devcroft_next_host::{
    checkouts::{CheckoutManager, RepoSelection},
    db::WorkspaceDb,
};

fn git(dir: &Path, args: &[&str]) -> Result<()> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    ensure!(
        out.status.success(),
        "git {:?} failed in {}: {}",
        args,
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}

fn measure_strategy(
    ws_db: &WorkspaceDb,
    manager: &CheckoutManager<'_>,
    root: &Path,
    tag: &str,
    selections: &[RepoSelection],
    strategy: bool,
    iterations: usize,
) -> Result<(Vec<u128>, u128)> {
    let mut times = Vec::with_capacity(iterations);
    for i in 0..iterations {
        let session_id = format!("bench-{tag}-{i}");
        let task_root = root.join(format!("task-{tag}-{i}"));
        let rel = format!("sessions/{session_id}");
        ws_db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO main.sessions (session_id, title, session_rel_path, created_at_ms, updated_at_ms)
                 VALUES (?1, ?1, ?2, 1, 1)",
                rusqlite::params![session_id, rel],
            )?;
            Ok(())
        })?;
        let start = Instant::now();
        let outcome = manager.prepare_session_checkouts(
            &session_id,
            &task_root,
            selections,
            strategy,
            None,
        )?;
        ensure!(outcome.ready, "materialization failed for {session_id}");
        times.push(start.elapsed().as_millis());
    }
    let mut sorted = times.clone();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2];
    Ok((times, median))
}

fn detect_filesystem(path: &Path) -> String {
    #[cfg(target_os = "macos")]
    {
        use std::ffi::{CStr, CString};
        use std::os::unix::ffi::OsStrExt;
        if let Ok(cpath) = CString::new(path.as_os_str().as_bytes()) {
            let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
            if unsafe { libc::statfs(cpath.as_ptr(), &mut stat) } == 0 {
                let fs = unsafe { CStr::from_ptr(stat.f_fstypename.as_ptr()) };
                return fs.to_string_lossy().into_owned();
            }
        }
        "unknown".to_owned()
    }
    #[cfg(not(target_os = "macos"))]
    {
        Command::new("df")
            .args(["-PT"])
            .arg(path)
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| {
                let text = String::from_utf8_lossy(&out.stdout);
                text.lines()
                    .nth(1)
                    .and_then(|line| line.split_whitespace().nth(1))
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "unknown".to_owned())
    }
}

fn main() -> Result<()> {
    let base_dir = std::env::args()
        .nth(1)
        .or_else(|| std::env::var("DEVCROFT_BENCH_DIR").ok())
        .filter(|s| !s.trim().is_empty());
    let temp = match base_dir {
        Some(dir) => {
            fs::create_dir_all(&dir)?;
            tempfile::tempdir_in(dir)?
        }
        None => tempfile::tempdir()?,
    };
    let filesystem = detect_filesystem(temp.path());
    let remotes = temp.path().join("remotes");
    let ws_root = temp.path().join("workspace");
    fs::create_dir_all(&remotes)?;
    fs::create_dir_all(ws_root.join("repos"))?;

    let ws_db = WorkspaceDb::new(
        std::sync::Arc::new(devcroft_next_host::db::HostDb::open(temp.path())?),
        "ws-bench".into(),
        ws_root.clone(),
    );
    ws_db.with_tx(|tx| {
        tx.execute("INSERT INTO profiles(profile_id,name,created_at_ms,updated_at_ms) VALUES ('prof-1','Bench',1,1)",[])?;
        tx.execute(
            "INSERT INTO workspaces (workspace_id, profile_id, name, created_at_ms, updated_at_ms)
             VALUES ('ws-bench', 'prof-1', 'Bench WS', 1, 1)",
            [],
        )?;
        Ok(())
    })?;

    let mut selections = Vec::new();
    let ignored_chunk = "x".repeat(40 * 1024); // 40 KB per ignored file

    // Seed 3 repos: 60 tracked source files each + 1,000 ignored files (~40 MB per repo = ~120 MB total)
    // across `node_modules/` and `target/`.
    for name in ["api", "web", "shared"] {
        let bare = remotes.join(format!("{name}.git"));
        fs::create_dir_all(&bare)?;
        git(&bare, &["init", "--bare", "--initial-branch=main"])?;

        let seed = temp.path().join(format!("seed-{name}"));
        fs::create_dir_all(seed.join("src"))?;
        git(&seed, &["init", "--initial-branch=main"])?;
        git(&seed, &["config", "user.name", "Bench"])?;
        git(&seed, &["config", "user.email", "bench@devcroft.local"])?;
        git(&seed, &["config", "commit.gpgsign", "false"])?;
        fs::write(seed.join(".gitignore"), "node_modules/\ntarget/\n")?;
        for idx in 0..60 {
            fs::write(
                seed.join(format!("src/mod_{idx:02}.rs")),
                format!("pub const DATA_{idx}: &str = \"{}\";\n", "a".repeat(4000)),
            )?;
        }
        git(&seed, &["add", "."])?;
        git(&seed, &["commit", "-qm", "Initial 60 tracked modules"])?;
        git(&seed, &["remote", "add", "origin", &bare.to_string_lossy()])?;
        git(&seed, &["push", "-q", "-u", "origin", "main"])?;

        let discovery = ws_root.join("repos").join(name);
        let status = Command::new("git")
            .args([
                "clone",
                "-q",
                &bare.to_string_lossy(),
                &discovery.to_string_lossy(),
            ])
            .status()?;
        ensure!(status.success(), "git clone failed");

        // Populate ignored node_modules/ and target/ in discovery clone (~40 MB, 1,000 files per repo).
        let nm = discovery.join("node_modules/pkg");
        let tgt = discovery.join("target/debug/deps");
        fs::create_dir_all(&nm)?;
        fs::create_dir_all(&tgt)?;
        for i in 0..500 {
            fs::write(nm.join(format!("m_{i:04}.js")), &ignored_chunk)?;
            fs::write(tgt.join(format!("d_{i:04}.rlib")), &ignored_chunk)?;
        }

        let repo_id = format!("repo-{name}");
        ws_db.with_tx(|tx| {
            tx.execute(
                "INSERT INTO main.workspace_repos (
                     workspace_repo_id, repo_name, clone_url, discovery_rel_path, default_branch, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, 'main', 1)",
                rusqlite::params![repo_id, name, bare.to_string_lossy(), format!("repos/{name}")],
            )?;
            Ok(())
        })?;
        selections.push(RepoSelection {
            workspace_repo_id: repo_id,
            repo_name: name.to_owned(),
            discovery_path: discovery,
            default_branch: "main".to_owned(),
            requested_base_ref: None,
            requested_branch: None,
        });
    }

    let manager = CheckoutManager::new(&ws_db);
    let iterations = 5;

    let (cow_times, cow_median) = measure_strategy(
        &ws_db,
        &manager,
        temp.path(),
        "cow-clean-git",
        &selections,
        true,
        iterations,
    )?;
    let (hl_times, hl_median) = measure_strategy(
        &ws_db,
        &manager,
        temp.path(),
        "hardlink-clean-git",
        &selections,
        false,
        iterations,
    )?;

    // Measure legacy full-tree copy + git clean -fdx baseline for direct comparison.
    let mut legacy_times = Vec::with_capacity(iterations);
    for i in 0..iterations {
        let legacy_root = temp.path().join(format!("legacy-{i}"));
        fs::create_dir_all(&legacy_root)?;
        let start = Instant::now();
        for sel in &selections {
            let dst = legacy_root.join(&sel.repo_name);
            #[cfg(target_os = "macos")]
            let ok = Command::new("cp")
                .arg("-cR")
                .arg(&sel.discovery_path)
                .arg(&dst)
                .status()?
                .success();
            #[cfg(not(target_os = "macos"))]
            let ok = Command::new("cp")
                .args(["--reflink=auto", "-R"])
                .arg(&sel.discovery_path)
                .arg(&dst)
                .status()?
                .success();
            ensure!(ok, "legacy cp failed");
            git(
                &dst,
                &["checkout", "-q", "-B", "devcroft-next/legacy", "HEAD"],
            )?;
            git(&dst, &["clean", "-fdx", "-q"])?;
        }
        legacy_times.push(start.elapsed().as_millis());
    }
    let mut legacy_sorted = legacy_times.clone();
    legacy_sorted.sort_unstable();
    let legacy_median = legacy_sorted[legacy_sorted.len() / 2];

    let report = serde_json::json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "filesystem": filesystem,
        "repos": 3,
        "ignored_files_total": 3000,
        "ignored_mb_total": 120,
        "iterations": iterations,
        "legacy_full_tree_copy_clean_ms": { "runs": legacy_times, "median": legacy_median },
        "clean_git_clone_cow_ms": { "runs": cow_times, "median": cow_median },
        "clean_git_clone_hardlink_ext4_fallback_ms": { "runs": hl_times, "median": hl_median },
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}
