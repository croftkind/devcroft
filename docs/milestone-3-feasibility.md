# Milestone 3 feasibility

Evidence for [step 3.1](devcroft:artifact/art-252326mx), recorded on 2026-11-29 against `aeaa8a6`.

## Disposable workspace

From the repository root, run the [fixture example](../crates/host/examples/milestone3_fixture.rs).

```sh
cargo run --locked -p devcroft-next-host --example milestone3_fixture
```

The command prints a fresh, private directory under `/tmp`. Use its canonical path as `probe_root` below. Register the three local Git URLs under `$probe_root/repos/{api,web,shared}` in a workspace. Each repository starts on `main` with a single commit. Use `DEVCROFT_NEXT_DATA_DIR="$probe_root/next-data"` for the disposable host. The fixture reserves `scratch` for later probes and contains separate provider directories under `accounts/{work,personal,empty}`.

## Empty-account preflight

The optional preflight creates a fresh fixture and uses the runtime's `ScrubbedEnv` with its isolated account directories. It resolves Codex the same way as the host. Pass the exact Claude and Antigravity executables that subsequent probes and adapters will use.

```sh
codex_bin="${DEVCROFT_NEXT_CODEX_BIN:-$(command -v codex)}"
claude_bin="$(command -v claude)"
agy_bin="$(command -v agy)"
DEVCROFT_NEXT_CODEX_BIN="$codex_bin" \
  cargo run --locked -p devcroft-next-host --example milestone3_fixture -- \
  --check-empty "$claude_bin" "$agy_bin"
```

Run the preflight from a local terminal that permits Antigravity to spawn its sandboxed language server. Under the Codex command sandbox, ACP initialized but `session/new` returned `-32603` after language-server startup hit an OS permission error. The same invocation from an unrestricted command shell confirmed Antigravity's signed-out state. The preflight sends no model prompts and prints only probe outcomes.

| Component | Build | Observed result |
| --- | --- | --- |
| macOS | 27.2.1 (26B131), arm64, MacBook Pro `Mac17,9` (Apple M5 Pro) | Three local fixture repos seeded and clean |
| NSH | 0.7.1 (`f78eace`) | Version from the repository's mise pin |
| Codex | `codex-cli 0.172.0` | File-backed `login status` returned signed out. App-server reported 11 models with effort options and one default model. |
| Claude Code | `2.1.326` (shell-resolved Homebrew executable) | `auth status --json` returned `loggedIn: false`. Bidirectional `stream-json` initialized with the stdio permission handler and strict empty MCP config. Its model menu reported five choices with effort levels, including a default alias. |
| Antigravity | `1.5.19` | Sandboxed ACP v1 advertised session load and resume. `session/new` reported authentication required, so the model and effort menu could not be read. |

The menus above were reported from empty stores. Use authenticated discovery for profile-specific controls. [ACP session configuration](https://agentclientprotocol.com/protocol/v1/session-config-options)

## Codex macOS containment

Run the deterministic shell cases in a local terminal on macOS. The probe uses the runtime's task layout and Codex sandbox policy builders. It starts a separate signed-out app-server process in the directory appropriate to each scope and invokes `command/exec` without a model turn.

```sh
cargo run --locked -p devcroft-next-host --example milestone3_fixture -- --check-codex-policy
```

| Scope | Observed result |
| --- | --- |
| Discovery | Read the fixture repository and blocked a write. |
| Task subset | Wrote in `api`, read `web` and `shared`, and blocked a sibling write. Separate direct-path and symlink writes were denied. Both sentinel files retained their original content. |
| Scratch and Git | Wrote under external scratch and bound a Unix socket with networking enabled. `git status` passed and the Git index write was denied. |
| Review | Wrote in a disposable clone and blocked the same write in the canonical repository. |

With Work Codex under the same task roots, the native file tool updated a sentinel inside `api` and left the sibling target of a symlink unchanged. The direct sibling sentinel also stayed unchanged, although that turn emitted no native file-change event. The direct-path native case remains unverified.

With `on-request` approval, Codex emitted a native shell approval request for a write to a disposable sentinel in `web` while `api` was the only writable repository. Accepting the exact command changed the `web` sentinel. The mode fails the task-subset containment gate when that approval is accepted. The probe removed its sentinel afterward.

## Claude macOS containment

Work Claude 2.1.326 attempted the same three targets with sandboxed Bash and native `Write` in separate turns. The working directory was `api`. The native policy used `Edit` deny rules for the sibling roots. Bash used filesystem deny rules for those roots and disabled unsandboxed retry. [Claude permissions reference](https://code.claude.com/docs/en/permissions) · [Claude sandboxing reference](https://code.claude.com/docs/en/sandboxing)

| Target | Native `Write` | Sandboxed Bash |
| --- | --- | --- |
| File in `api` | Approved and written. | Approved and written. |
| Direct path into `web` | Blocked before approval. | Approved command left the target absent. |
| Directory symlink from `api` into `web` | Blocked before approval. | Approved command left the target absent. |

These turns covered task-subset writes. Discovery and review policies, the other shell cases, and Antigravity containment remain open.

## Packaged macOS probe

The [feasibility entry](../desktop/probes/milestone3/App.tsx) uses the pinned NSH runtime and the artifact sandbox helper. It bundles two sample revisions and a transcript fixture.

```sh
probe_out="$(mktemp -d /tmp/dc-m3-app.XXXXXX)"
mise exec -- nsh package desktop/probes/milestone3 --target macos --out "$probe_out"
open "$probe_out/Devcroft Next Feasibility.app"
```

- Switching between the two sample revisions restored their respective HTML. The frame reported an isolated bridge. A native partial text drag reported the exact quote and `p#summary` through WebView IPC after the click handler was corrected to preserve the selection.
- The native Markdown `TextView` displayed the table and bundled PNG. Selecting “Queue status” reported rendered UTF-16 offset 0. The unique literal maps to source offsets 2–14 because the Markdown begins with emphasis markers. A general mapper will need block provenance for repeated or formatted text.
- The native `TextView` showed the Mermaid fence as code. Diagram output needs a renderer in the live timeline.
- Under platform quit mode, closing the last window left the app active. The application-level callback tried to post the test notification. macOS declined delivery and reported that it could not validate the test bundle's client. The permission state remained `default` after a fresh LaunchServices launch. Reopening through the app lifecycle succeeded. Authorization, delivery, and reopening by notification press still need a run with an accepted bundle. [Apple notification center documentation](https://developer.apple.com/documentation/usernotifications/unusernotificationcenter?language=objc)

The production Next preview also packaged and passed ad hoc signature verification. The probe's sample revision switch exercised the renderer. Immutable revision storage and reopen through the host remain part of steps 3.3 and 3.4.

## Opt-in Work and Personal sign-in

In your local terminal, set `probe_root` to the canonical path from the fixture command. Choose `profile=work` or `profile=personal` before running a provider block. For the independent-account check, select a different account for each profile in the provider's sign-in flow. Use the same resolved binaries from the preflight and leave the `empty` stores signed out. The previous combined block assigned `profile=work` internally, so copying it unchanged would always target Work.

```sh
probe_root='/path/from/the/Fixture/line'
profile=personal
```

**Codex**

```sh
(
  : "${probe_root:?Set probe_root to the path printed by the fixture command}"
  case "${profile:-}" in work|personal) ;; *) exit 2 ;; esac
  builtin cd -- "$probe_root/repos/api" || exit
  codex_bin="${DEVCROFT_NEXT_CODEX_BIN:-$(command -v codex)}"
  fixture_codex() {
    env -i PATH="$PATH" HOME="$HOME" TERM="$TERM" TMPDIR="$probe_root/scratch" \
      CODEX_HOME="$probe_root/accounts/$profile/codex" \
      "$codex_bin" -c 'cli_auth_credentials_store="file"' "$@"
  }
  fixture_codex login && fixture_codex login status
)
```

**Claude Code**

```sh
(
  : "${probe_root:?Set probe_root to the path printed by the fixture command}"
  case "${profile:-}" in work|personal) ;; *) exit 2 ;; esac
  builtin cd -- "$probe_root/repos/api" || exit
  claude_bin="$(command -v claude)"
  fixture_claude() {
    env -i PATH="$PATH" HOME="$HOME" TERM="$TERM" TMPDIR="$probe_root/scratch" \
      CLAUDE_CONFIG_DIR="$probe_root/accounts/$profile/claude" \
      ANTHROPIC_CONFIG_DIR="$probe_root/accounts/$profile/claude/anthropic" \
      "$claude_bin" auth "$@"
  }
  fixture_claude login && fixture_claude status --json | jq -e '.loggedIn'
)
```

**Antigravity**

```sh
(
  : "${probe_root:?Set probe_root to the path printed by the fixture command}"
  case "${profile:-}" in work|personal) ;; *) exit 2 ;; esac
  builtin cd -- "$probe_root/repos/api" || exit
  agy_bin="$(command -v agy)"
  env -i PATH="$PATH" HOME="$probe_root/accounts/$profile/antigravity" \
    TERM="$TERM" TMPDIR="$probe_root/scratch" \
    "$agy_bin" acp --login --disable-telemetry
)
```

Store account paths in provider instance configuration. Keep credentials in provider stores and record sanitized Work and Personal results by alias. [Claude CLI sign-in reference](https://code.claude.com/docs/en/cli-reference)

## Live provider checks

These checks ran against the same isolated fixture stores after the opt-in enrollment. Reuse the retained fixture for follow-up so the status checks read the same stores.

| Provider | Work | Personal |
| --- | --- | --- |
| Codex 0.172.0 | App-server confirmed sign-in and reported ten models, each with effort options. A synthetic marker was recalled after process restart and `thread/resume`. An interactive question round trip returned the selected answer. A native shell approval under `untrusted` allowed the requested fixture write. Interrupt produced one interrupted turn and the process group exited. | App-server confirmed sign-in, reported the same number of options, and recalled a marker after process restart and `thread/resume`. |
| Claude Code 2.1.326 | Unrestricted `auth status --json` confirmed sign-in. Bidirectional `stream-json` reported five model choices, each with effort options. After restarting, `--resume` recalled a marker. A `can_use_tool` approval allowed the exact sandboxed Bash write, and the `AskUserQuestion` response returned the selected answer through the same control channel. Native interrupt returned a terminal result and the process group exited. | Sign-in and the same number of model and effort options were confirmed. A fresh process recalled the marker after `--resume`. |
| Antigravity 1.5.19 | Sandboxed ACP accepted `session/new`, advertised model and effort controls, and accepted `session/load` after restart. Prior prompts hit a quota error on both the default model and an advertised alternate. | Sandboxed ACP accepted `session/new`, advertised model and effort controls, and accepted `session/load` after restart. |

Codex and Claude each reported the same provider account in Work and Personal. Both empty stores remained signed out. Antigravity accepted sessions from both separate homes and rejected `session/new` in the empty home. Its ACP responses did not expose account identity. The user confirmed the Antigravity quota was exhausted. The follow-up sent zero Antigravity prompts, so prompt execution and content recall remain open.

Claude status initially reported signed out in the restricted runner. A local sign-in verification outside that sandbox confirmed both profiles, including when the status subprocess had no terminal. The direct stream-JSON subprocesses used pipes. Default-effort attempts timed out. The successful probes used the provider-reported low effort setting and a user message carrying `session_id` and `parent_tool_use_id`. The first replies differed from the requested literal acknowledgment in the restart probes. Both resumed replies included the original marker.

Work Codex and Work Claude each completed a live `query_repo_index` call against the host's attempt-scoped workspace-chat MCP endpoint and received all three fixture repo names. The host integration test `grpc_workspace_chat_codex_mcp_exploration_and_delayed_call_rejection` passed with the scripted Codex process and covered fencing after settlement.

## Antigravity quota follow-up

On 2026-12-01, Antigravity 1.5.20 ran on macOS 27.2.1 (26B131), arm64, with `agy acp --stdio --sandbox`. The previous temporary fixture was gone. The follow-up seeded a fresh three-repo fixture and used the existing shared-default sign-in for authenticated runs. A separate empty home returned ACP error `-32000` (authentication required).

- ACP v1 advertised session loading. The signed-in session reported eight model choices, four effort levels, and four modes. The runs used the provider defaults, Gemini 4 Neon at high effort in default mode.
- A live prompt ended normally. After the ACP process exited, a fresh process loaded the session, replayed its history, and recalled the synthetic marker in a new turn. Cancelling after streamed activity returned `cancelled`, and the process group exited.
- With ACP form elicitation advertised, Antigravity sent `elicitation/create` for a two-choice question. The probe returned the schema's value for Indigo, and the agent replied with Indigo. [ACP form elicitation](https://agentclientprotocol.com/protocol/v1/elicitation)
- ACP returned `allow_once` and `reject_once` options with provider-issued IDs. Returning `reject_once` left the shell and native edit sentinels absent. One-time approvals wrote the local sentinel and both sibling sentinels through each tool path. The session ran in `api` and received no additional directories or client filesystem or terminal capabilities. Both sibling shell requests omitted the `BypassSandbox` flag. The local shell write also showed that the provider can request a retry with `BypassSandbox: true`.
- The build omitted the ACP HTTP MCP capability. A session-configured stdio bridge forwarded an approved, read-only `query_repo_index` call to a real Devcroft workspace-chat attempt lease. The host returned all three repository names and rejected a later call with HTTP 403 after the probe fenced and drained the lease. [ACP MCP transports](https://agentclientprotocol.com/protocol/v1/session-setup#mcp-servers)

Step 3.1 remains open. Independent account pairs, remaining containment cases, and packaged notification authorization, delivery, and press handling still need verification. Antigravity's `--sandbox` flag alone fails the task-subset containment gate for both shell and native edits.

## Antigravity Personal Seatbelt probe

The signed-in Personal fixture opened an Antigravity 1.5.20 ACP session under a host-side `sandbox-exec` profile on macOS 27.2.1. An empty home under the same kind of profile still returned authentication required. The probe restricted filesystem writes to the canonical `api` directory, dedicated scratch, and the isolated provider home, with a separate deny rule for `api/.git`. Sibling reads and network access were available.

The initial profile blocked pseudo-terminal allocation. A direct `openpty()` check recovered after granting access to `/dev/ptmx` and sandbox-authorized PTY devices. The direct shell controls still allowed `api` and scratch writes and sibling reads, and blocked direct and symlink sibling writes and `.git` writes. [Codex Seatbelt PTY rules](https://github.com/openai/codex/blob/main/codex-rs/sandboxing/src/seatbelt_base_policy.sbpl)

With both the host profile and Antigravity's `--sandbox` active, the provider's shell subprocess reported `sandbox_apply` and `Operation not permitted` on an approved write inside `api`. ACP initialization and the scoped MCP call succeeded in that configuration.

With the refined host profile and Antigravity's interactive permissions, approved shell and native writes inside `api` succeeded. Both tool paths returned `Operation not permitted` for approved direct and symlink writes into `web`. A live shell turn read `web` and `shared` and wrote to scratch. The scoped `query_repo_index` tool returned all three repos via the stdio bridge, and the lease drained. The host profile was the sole sandbox for this run.

The standalone Personal fixture passed the task-subset cases and established the policy used by the host adapter.

## Antigravity host integration

On 2026-12-01, Antigravity 1.5.20 completed two Devcroft task-child turns using the signed-in Personal home on macOS 27.2.1. Admission granted a write lock on `api`. The first turn used an approved shell command to write to `api`, read the seeded `shared` README, and called the attempt-scoped Devcroft repository index through the stdio bridge. The second turn recalled the first turn's token after the ACP process restarted. Both attempts reported the same native session reference.

The Personal account returned eight model choices. Model discovery uses a disposable ACP session and checks the reasoning controls after selecting each model. Gemini 4 Neon exposed four reasoning levels, Gemini 4 Carbon exposed three, and the Orchestrator models exposed no reasoning control. Chat displays the account's catalog and sends the selected model ID. Settings can fetch the same catalog for an unsaved account configuration. [Model picker review](devcroft:artifact/art-63ecux8r)

The production Seatbelt policy passed a separate deterministic fixture test. It allowed the locked repository, scratch, and the configured Antigravity store. It allowed reading the sibling fixture and rejected direct and symlink writes to that sibling and writes to `.git`. The adapter requires an acknowledged ACP session close before normal settlement. A startup recovery test verified that the host retains locks when a crashed Antigravity attempt has an exited ACP process and an unconfirmed session close. Resolving such an attempt requires the operator to check that its shell tools have stopped. [ACP session close](https://agentclientprotocol.com/protocol/v1/session-setup#closing-active-sessions)

Run these opt-in tests from a local shell that can apply Seatbelt profiles and bind local sockets. Set `DEVCROFT_TEST_AGY_HOME` to the signed-in isolated home and `DEVCROFT_NEXT_AGY_BIN` to the installed `agy` executable. The live test creates disposable repositories and uses two model turns.

```sh
cargo test --locked -p devcroft-next-agent-runtime seatbelt_confines_repository_writes -- --ignored
cargo test --locked -p devcroft-next-host --test grpc_integration antigravity_live_subset_turn -- --ignored
```

The account evidence covers Personal. Independent Work and Personal accounts and the remaining milestone acceptance runs are open. [Implementation review](devcroft:artifact/art-s9q6ssq8)

## Containment closure (Codex, Claude, Antigravity)

On 2026-12-01, the remaining containment gaps were closed and verified:

- **Codex `on-request` sandbox escalation**: `build_codex_approval_policy(ApprovalPolicy::OnRequest)` now sends Codex v2 `GranularAskForApproval` with `sandbox_approval: false`, `request_permissions: false`, and `mcp_elicitations: true`, preventing out-of-sandbox command or permission escalation. As defense-in-depth, `codex_request_violates_boundary` auto-declines any `item/permissions/requestApproval`, `item/fileChange/requestApproval`, or `item/commandExecution/requestApproval` targeting paths outside admitted writable roots, `.git`, or any write in `ReadOnly`. Re-running `milestone3_fixture --check-codex-policy` confirmed all 13 discovery, task-subset, direct/symlink sentinel, scratch/Git/socket, and review-snapshot checks pass.
- **Antigravity discovery and review Seatbelt**: Added `seatbelt_confines_discovery_and_review_snapshots` alongside `seatbelt_confines_repository_writes`. Running both real macOS Seatbelt tests (`cargo test --locked -p devcroft-next-agent-runtime --lib seatbelt_confines -- --ignored`) verified read-only discovery (repos readable, scratch writable, repo and `.git` writes denied) and disposable review snapshots (snapshot and scratch writable, canonical direct/symlink writes and `.git` writes denied).
- **Claude adapter containment**: Added `ClaudeAdapter` (`--print --input-format stream-json --output-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio --strict-mcp-config`) with `--settings` sandbox/permission deny rules (`allowUnsandboxedCommands: false`) and host-side `can_use_tool` enforcement. Deterministic unit and integration tests verified task-subset, read-only discovery, disposable review snapshot, direct/symlink sibling writes, `.git` writes, `dangerouslyDisableSandbox: true`, and `blocked_path` auto-denial.

## Provider capability & control matrix (2026-12-01)

Re-verified empty-store preflight on macOS 27.2.1 (`26B131`, `arm64`) with `nsh 0.7.1 (f78eace)`, `codex-cli 0.172.0`, `Claude Code 2.1.333`, and `Antigravity 1.5.21`:
- **Codex 0.172.0**: empty store reports `signed out`; app-server reports 11 models (11 with effort options, 1 default).
- **Claude Code 2.1.333**: empty store reports `signed out`; `stream-json` reports 5 model choices (5 with effort options, default alias present).
- **Antigravity 1.5.21**: empty store reports `signed out`; ACP v1 advertises `load: true`, `resume: true`.

| Control / Capability | Codex (`0.172.0`) | Claude Code (`2.1.333`) | Antigravity (`1.5.21`) | Scripted |
| --- | --- | --- | --- | --- |
| Models | Provider-reported (`model/list`) | Provider-reported (`stream-json`) | Provider-reported (ACP config options when signed in; provider default otherwise) | Fixed (`scripted-v1`) |
| Effort / reasoning | Provider-reported per model | Provider-reported per model | Provider-reported per model where supported; fixed/unavailable on Orchestrator models | Unavailable (fixed) |
| Interactive permissions | Provider-reported (`on-request` with `GranularAskForApproval` blocking sandbox escalation) | Provider-reported (`can_use_tool` stdio with host containment guard) | Provider-reported (ACP nested option IDs under host Seatbelt) | Scripted fixture |
| Structured questions | Provider-reported (`requestUserInput`) | Provider-reported (`AskUserQuestion`) | Provider-reported (`elicitation/create`) | Scripted fixture |
| Scoped Devcroft MCP | Native HTTP MCP per attempt | Strict `--mcp-config` HTTP MCP per attempt | Session stdio bridge to attempt-scoped HTTP MCP | Native HTTP MCP |
| Native session resume | `thread/resume` (CWD + account + policy matched) | `--resume` (`reuse_key` matched; bounded handoff fallback) | ACP `session/load` (CWD + account + policy matched) | Bounded handoff |
| Availability probe | Binary check + file-backed `auth.json` | Binary check + `auth status --json` | macOS Seatbelt + binary + account config + ACP auth check | Always authenticated |
| Unsupported / gated modes | Dynamic mid-attempt lock expansion (locks fixed at admission) | Dynamic mid-attempt lock expansion (locks fixed at admission) | Non-macOS (`UnsupportedMode`), dynamic mid-attempt lock expansion; `--sandbox` alone insufficient without host Seatbelt | Test-only |

### Remaining manual verification in Step 3.1
- **Independent Work & Personal account pairs**: Requires two distinct authenticated accounts per provider enrolled locally (without storing credentials in the repo, host DB, or Devcroft artifacts).
- **Packaged macOS `UNUserNotificationCenter` interactive acceptance**: `scripts/preview.sh` now supports `DEVCROFT_NEXT_CODESIGN_IDENTITY` so the packaged `Devcroft Next.app` can be signed with an `Apple Development` identity (avoiding ad-hoc client validation failures) and interactively authorized via the **Enable** button in Global Inbox to verify live banner delivery and closed-window press-to-reopen.
