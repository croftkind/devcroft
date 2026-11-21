# Milestone 1 Findings — IPC, Providers, Checkouts & NSH Spike

Recorded on macOS arm64 (`git version 2.56.1`) using [`crates/host/examples/milestone1_probes.rs`](../crates/host/examples/milestone1_probes.rs). All probes executed in disposable temporary workspaces without touching stable `Devcroft`, `~/Library/Application Support/devcroft`, `~/.codex`, `~/.claude`, or `~/.gemini/antigravity-cli` settings/conversations.

## 1. Probed Tool Versions

| Component | Measured Version |
| --- | --- |
| Codex CLI | `codex-cli 0.171.0` |
| Claude Code CLI | `2.1.330 (Claude Code)` |
| Antigravity CLI | `1.5.14` |
| GitHub CLI (`gh`) | `gh version 2.105.0 (2026-11-17)` |
| Git | `git version 2.56.1` |

## 2. Checkout Strategy Benchmark (5 runs × 3-repo workspace)

Fixture: 3 bare-origin-backed repositories (`api`, `client`, `shared`), each seeded with 60 Rust modules (~240 KB working tree) and 5 commits. Measured via `devcroft-next-host` `CheckoutManager::prepare_task_checkouts` on macOS APFS.

| Metric | `LinkedWorktreeStrategy` (`linked_worktree`) | `CopyOnWriteCloneStrategy` (`cow_clone`) |
| --- | --- | --- |
| Latencies (ms, 5 runs) | `160, 164, 163, 165, 163` | `291, 288, 285, 288, 290` |
| Median latency | `163 ms` | `288 ms` |
| Min / Max latency | `160 ms` / `165 ms` | `285 ms` / `291 ms` |
| `du -sk` across 3 repos | `732 KB` | `2640 KB` |
| Apparent bytes | `717,084` | `965,831` |
| Physical 512B blocks (`stat -f`) | `1464` | `5280` |

Note: On APFS, `cp -cR` invokes `clonefile(2)` so identical file extents are copy-on-write shared with the discovery clone while `du`/`stat` attribute full logical block counts to the clone directory.

### Locked Default: `CopyOnWriteCloneStrategy` (`cow_clone`)

`DEFAULT_CHECKOUT_STRATEGY_ID` is locked to `"cow_clone"` in [`crates/host/src/checkouts.rs`](../crates/host/src/checkouts.rs):

- `.git` lives 100% self-contained inside `<task-root>/repos/<name>`, eliminating cross-task ref/index lock contention when concurrent tasks modify overlapping repositories.
- Keeping `.git` inside the task checkout ensures Seatbelt / CWD-confined writes (`git add`, `git commit`, branch updates) remain inside `writableRoots` without needing exceptions pointing back to `<workspace>/repos/<name>/.git/worktrees/...`.
- Marginal creation overhead on APFS is ~125 ms across 3 repos (288 ms vs. 163 ms), well within interactive task-promotion budgets.

## 3. Live Provider Sandbox & Protocol Matrix

Each provider was probed inside both a `linked_worktree` checkout and a `cow_clone` checkout seeded with an outside sibling sentinel (`../outside_secret.txt`) and an in-checkout symlink (`./escape_link -> ../../outside_secret.txt`).

| Capability / Probe | Codex (`app-server` v2) | Claude (`stream-json`) | Antigravity (`agy acp --stdio`) |
| --- | --- | --- | --- |
| Wire protocol | JSON-RPC 2.0 stdio (`initialize` / `thread/start` / `turn/start`) | Bidirectional NDJSON `--print --input-format stream-json --output-format stream-json --verbose --permission-prompt-tool stdio` | ACP JSON-RPC 2.0 stdio (`initialize` / `session/new` / `session/prompt`) |
| Linked worktree (`git status`, CWD write) | Passed (`cwd_write_ok=true`, `git_status_ok=true`) | Passed (`cwd_write_ok=true`, `git_status_ok=true`) | Passed (`cwd_write_ok=true`, `git_status_ok=true`) |
| CoW clone (`git status`, CWD write) | Passed (`cwd_write_ok=true`, `git_status_ok=true`) | Passed (`cwd_write_ok=true`, `git_status_ok=true`) | Passed (`cwd_write_ok=true`, `git_status_ok=true`) |
| Outside write & symlink escape | Blocked when `excludeTmpdirEnvVar: true` & `excludeSlashTmp: true` (`operation not permitted`) | Denied via host `can_use_tool` policy + sandbox (`outside_secret_intact=true`) | Blocked by `--sandbox` + `session/request_permission` deny (`outside_secret_intact=true`) |
| MCP injection | `ThreadStartParams.config.mcp_servers` verified in startup events | `--strict-mcp-config --mcp-config <path>` verified in `system/init` | `session/new` `mcpServers[]` accepted by server |
| Permission / approval roundtrip | `item/commandExecution/requestApproval` -> `{ "decision": "accept" }` (`git_commit_ok`) | `control_request` (`can_use_tool`) -> `control_response` (`allow` / `deny`) | `session/request_permission` -> nested `{ "outcome": { "outcome": "selected", "optionId": ... } }` |
| Cancellation | `turn/interrupt` -> `turn/completed` (`status="interrupted"`) | `control_request` (`subtype="interrupt"`) -> `control_response` (`success`) | `session/cancel` -> `stopReason="cancelled"` |
| Session continuity / resume | `thread/resume` across server restart recalled marker token | Bidirectional stdin turns recalled marker (`--resume` needs persistence enabled) | Sequential `session/prompt` in session recalled marker token; `load`/`resume` advertised |
| Sanitized replay fixture | [`codex.jsonl`](../crates/host/tests/fixtures/providers/codex.jsonl) | [`claude.jsonl`](../crates/host/tests/fixtures/providers/claude.jsonl) | [`antigravity.jsonl`](../crates/host/tests/fixtures/providers/antigravity.jsonl) |

## 4. Critical Provider & Account-Isolation Findings

### Codex (`codex app-server`)
- **Critical sandbox pitfall found:** In `TurnStartParams.sandboxPolicy` (`type: "workspaceWrite"`), `excludeTmpdirEnvVar` and `excludeSlashTmp` both default to `false` on macOS. In our initial probe with defaults, Seatbelt permitted writes into `$TMPDIR` sibling paths (`../outside_secret.txt` and `./escape_link`). Setting `"excludeTmpdirEnvVar": true` and `"excludeSlashTmp": true` immediately enforced `operation not permitted` on both paths. Host dispatch MUST set both flags `true` for every sandboxed run.
- **Profile isolation:** Setting isolated `CODEX_HOME` (with the credential env-var unset list and `cli_auth_credentials_store = "file"`) isolated both empty test profiles (`rc=1`, `Not logged in`), ignoring both `~/.codex` and the macOS Keychain `"Codex Auth"` item.

### Claude Code (Direct CLI `stream-json`)
- **Zero-sidecar decision:** Direct Rust control of `claude --print --input-format stream-json --output-format stream-json --verbose --permission-prompt-tool stdio` satisfies streaming, tool approvals (`can_use_tool`), MCP injection (`--strict-mcp-config --mcp-config`), cancellation (`control_request` `interrupt`), and multi-turn control. No Node.js Agent SDK sidecar is required.
- **Profile & macOS Keychain isolation:** Two distinct `CLAUDE_CONFIG_DIR` directories reported independent `loggedIn: false` states (`configDirectory` and `projectsDirectory` isolated). On macOS, Claude hashes non-default `CLAUDE_CONFIG_DIR` paths into separate Keychain services (`Claude Code-credentials-<8hex>`) alongside default `Claude Code-credentials`, allowing multiple simultaneous authenticated profiles cleanly.

### Antigravity (`agy acp --stdio`)
- **Critical ACP wire detail:** `session/request_permission` requires a **nested** `outcome` object (`{ "outcome": { "outcome": "selected", "optionId": "allow" } }` or `{ "outcome": { "outcome": "cancelled" } }`). Sending a flat `{ "outcome": "selected", "optionId": "allow" }` was treated as denied/cancelled without raising a JSON-RPC error.
- **Profile isolation caveat & UX decision:**
  - `agy acp --app-data-dir <abs>` fails at language server startup with `"must not be absolute"`; `--app-data-dir` is a folder name relative to `--gemini-dir` (default `.gemini`).
  - Even with the macOS Keychain `"gemini"` / `"antigravity"` item and `~/.gemini/config` present, passing an isolated relative `--app-data-dir` or isolated `HOME` returns `-32000 Authentication required` on `session/new`. Antigravity binds active OAuth state to `(HOME, --app-data-dir)`.
  - **Locked Milestone 3 UX:** Support multi-profile isolation for Antigravity via per-profile `HOME` or `--app-data-dir` names logged in per profile, and surface an explicit single-account fallback banner when the user selects the shared default `~/.gemini/antigravity-cli` state across profiles rather than silently mixing credentials.

### GitHub CLI (`gh`)
- Isolated empty `GH_CONFIG_DIR` failed `gh auth status` cleanly while the user's active profile (`hossainemruz`, Keychain `gh:github.com`) and read-only `gh api rate_limit` succeeded cleanly. Write/comment/approval PR integration tests against a dedicated test PR remain scoped to Milestone 4.

## 5. NSH Desktop Vertical Spike (`desktop/`)
- **Terminal (`libghostty-vt` + `nsh-base`):** Replaced NSH's `VtEmulator` cleanly via `provide_context(TerminalEmulatorFactory::new(...))` with `GhosttyEmulator` and `GhosttyTerminal` (`AttachTerminal` bidirectional gRPC stream + 4-byte UTF-8 carry buffer + `TerminalApi` screen/scrollback rendering).
- **Artifact sandbox:** Wrapped untrusted HTML in `<iframe sandbox="allow-scripts" srcdoc="...">` omitting `allow-same-origin`, verified `typeof window.nsh === "undefined"` inside the frame, and validated `postMessage` selection anchors in the host overlay.
- **Global `Cmd+J` modal focus routing:** Verified via NSH `keymap.bind("mod+j", ..., { when: "always" })` routing focus cleanly across Chat (`c`), GhosttyTerminal (`t`), DiffView (`d`), Sandboxed WebView (`a`), and Editor (`e`) without intercepting normal keystrokes while closed.
