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

Work Codex and Work Claude each completed a live `query_repo_index` call against the host's attempt-scoped workspace-chat MCP endpoint and received all three fixture repo names. The host integration test `grpc_workspace_chat_codex_mcp_exploration_and_delayed_call_rejection` passed with the scripted Codex process and covered fencing after settlement. Live scoped MCP for Antigravity remains open.

Step 3.1 remains open. Outstanding checks include independent account pairs, successful Antigravity turns and its live interaction and MCP behavior, remaining containment cases, and notification authorization, delivery, and press handling.
