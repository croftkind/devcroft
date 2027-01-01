# Background handoff generation decision

**Defer background generation.** Keep deterministic handoff as the default,
offer local selection on explicit opt-in, and recover omitted evidence on
demand. No scheduler, cache or new provider access ships with this evaluation.

In the two-second simulation, a milestone trigger saved 14 seconds across
14 requests but started five extra generations. Its p95 wait stayed at two
seconds. Idle generation wasted seven of eleven starts. Even these estimates
assume the user requests a summary on almost every return. There is no live
evidence that a model improves continuation quality.

## Reproduction

Run from the repository root. All three host probes use disposable SQLite
fixtures. They print aggregate measurements and synthetic case names only.

```sh
cargo test --locked -p devcroft-host --lib -- handoff_retention_probe indexed_pages_recover compare_handoff_paths --test-threads=1 --nocapture
python3 scripts/evaluate_handoff.py
```

See [the retention fixture](../crates/host/src/orchestrator/rollover.rs),
[the paired scenarios](../crates/host/src/orchestrator/handoff_evaluation.rs),
[the long-thread fixture](../crates/host/src/orchestrator/history.rs) and
[the trigger inputs and validity checks](../scripts/evaluate_handoff.py).
Measurements include the review fixes through `ff1df57`. Timings are from
a local debug build and are sensitive to machine load. There are
no timing assertions.

## Evidence and admission costs

The pre-change probe on `d6821c7` used the same goal, separate correction
and six result-bearing replies as the checked-in retention fixture. The old
probe read the former string return directly. These are recorded values,
not measurements of the old code by the current test. Each size below is
per assistant reply. The result count checks exact markers at reply ends.

| KiB | Old fresh goal + correction | Old results | Old bytes | New bytes | Scripted selection bytes | Old → new fresh µs | Old → new candidate µs |
|---:|:---:|---:|---:|---:|---:|---:|---:|
| 1 | both | 6 | 6,405 | 6,729 | 7,223 | 249 → 1,089 | 246 → 1,081 |
| 2 | neither | 3 | 8,192 | 12,873 | 13,367 | 233 → 1,154 | 237 → 1,134 |
| 4 | neither | 1 | 8,192 | 16,019 | 16,433 | 242 → 1,196 | 239 → 1,183 |
| 12 | neither | 0 | 8,192 | 16,019 | 16,433 | 250 → 1,211 | 251 → 1,201 |

Both current variants retained both user markers and all six results in
all four cases. Longer dialogue was clipped. The scripted choice cites the
correction and last result. A text query for the correction alone returned
201 bytes in 346–411 µs. The original rollover kept the goal in every case,
lost the correction above 1 KiB and retained 6/3/0/0 results respectively.

The two admission columns measure mean history preparation over 50 iterations,
including rendering the fallback for a resume candidate. A successful resume
receives zero history bytes. These estimates exclude checkout I/O, write-safety
capture, provider launch, network and the first model action.

### Paired host measurements

Each cell gives compact bytes and nearest-rank p50 / p95 microseconds over
20 repetitions per path, on the same source rows. Fresh includes deterministic
preparation and rendering. Scripted includes building eligible model input,
validating a fixed latest-correction selection and rendering. Lookup uses
one exact ID and returns the historical result before MCP transport. These
operations have different purposes. Retrieval supplements a handoff.

| Synthetic history | Fresh | Scripted | Lookup |
|---|---:|---:|---:|
| Cold wake | 12,886 · 1,290 / 1,454 | 12,976 · 6,876 / 7,066 | 197 · 203 / 262 |
| Quick switch | 12,886 · 1,229 / 1,383 | 12,976 · 6,710 / 6,856 | 197 · 201 / 222 |
| Idle without return | 12,886 · 1,210 / 1,304 | 12,976 · 6,701 / 6,803 | 197 · 204 / 229 |
| Eight corrections | 10,975 · 1,177 / 1,314 | 11,065 · 5,504 / 5,627 | 197 · 201 / 222 |
| 256 KiB tool output | 12,938 · 2,132 / 2,235 | 13,028 · 7,604 / 7,684 | 197 · 204 / 245 |
| Five rollover builds | 23,764 · 3,164 / 3,306 | 23,618 · 66,393 / 66,747 | 203 · 204 / 228 |

The first three rows hold content constant and vary the return pattern in
the replay below. Quick switches and absent users would incur no on-demand
generation in production. Every path returned the latest correction. Both
frames preserved the goal, and no raw tool marker appeared. A selection
can displace dialogue near the frame limit. The durable record retains its
own budget. The five-build case suggests profiling input construction first.

On a separate 10,005-row thread an omitted Unicode correction took 324 µs
by ID (208 bytes), or 79 text pages and 34.00 ms total. One repeated-text
page returned eight hits in 970 bytes and 531 µs. The additional round trips
could dominate a real search.

## Trigger sensitivity

The replay uses 18 synthetic opportunities including two with no return,
two switches without generation and 14 requested summaries. A large turn
is a fixture flag. Idle starts 30 seconds after a flagged turn if still
idle. A milestone starts immediately after marked work finishes. A stale
or unfinished result is discarded and the ordinary foreground request runs
on demand. Count a cancelled start as one whole call for conservative cost.
Changes occur after a job starts. Staleness takes precedence over lateness
when both apply. No queueing, contention or retry penalty is modeled. The wait distribution
covers only generation time for the 14 requests. Host work still applies.

| Fake duration | Trigger | Starts in background | Used | Stale | Late | Unused | Total calls | Wait saved | Wait p50 / p95 |
|---:|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 0.5 s | Idle | 11 | 5 | 4 | 0 | 55% | 20 | 2.5 s | 0.5 / 0.5 s |
| 0.5 s | Milestone | 12 | 8 | 2 | 0 | 33% | 18 | 4 s | 0 / 0.5 s |
| 2 s | On demand | 0 | 0 | 0 | 0 | n/a | 14 | 0 s | 2 / 2 s |
| 2 s | Idle | 11 | 4 | 4 | 1 | 64% | 21 | 8 s | 2 / 2 s |
| 2 s | Milestone | 12 | 7 | 2 | 1 | 42% | 19 | 14 s | 0 / 2 s |
| 10 s | Idle | 11 | 3 | 4 | 2 | 73% | 22 | 30 s | 10 / 10 s |
| 10 s | Milestone | 12 | 5 | 2 | 3 | 58% | 21 | 50 s | 10 / 10 s |

Unused includes absent users and returns without a request. At two seconds
the incremental cost would be seven or five full call equivalents. Real
generation cost, power use and provider token counts are unknown. The offline
runs made zero live model calls, spent $0 and observed no provider cache
read data. Provider TTLs are estimates and supplied no evidence of a hit.
Host readiness and simulated wait cannot measure time to a useful first action.

## Conditions for revisiting

- Collect authorized paired first actions on identical prompts and repository
  snapshots with blinded scoring. Live sample size is zero. Require at least
  90% successful continuation, 95% confirmed-decision recall and zero false
  approvals or disclosures. Report actual model, cache reads, tokens, cost,
  unused rate and latency distribution. Require improvement over on-demand
  selection with preserved quality and acceptable tail latency.
- If justified, test a milestone-only pilot behind separate default-off
  consent per profile and destination. Preserve local-only choices and
  isolation capability checks. Cap at one generation at a time per host,
  coalesce by thread, limit to one per milestone and three per profile per
  day, and keep the paid budget at zero. Bound input, response and timeout
  as for on-demand calls. Unused calls expose excerpts to a model with no
  corresponding user benefit and consume local resources.
- Keep candidate results ephemeral. Compare the full source identity and
  revision vector at start, completion and use. Include the workspace,
  conversation, covered sequence, checkpoint, edits and corrections, access
  epoch, profile, account, model, destination, configuration, working directory,
  attached checkouts, linked task,
  artifact and PR revisions, policy, cancellation and cleanup epochs.
  Increment epochs even when a setting is later restored. The offline checks
  perturb each field independently, including changes at a fixed sequence.
  On mismatch discard the result and take the foreground path. Refresh Git
  only for known fresh launches or rollover under ordinary checkout rules.
  Resume candidates remain SQLite-only.
- Cancel on new input, revocation, profile change, cleanup or shutdown.
  Never wait for a background job at admission, acquire a write lock, create
  a work turn, advance native coverage, clear a native reference or replace
  a checkpoint. Keep raw evidence out of telemetry. Disable the flag,
  cancel jobs and drop all results to roll back. Require separate review
  and fake-clock tests for stale completions, races, restart, cancellation,
  fallback and zero network while disabled. Supporting invalidation, resource
  contention and private data deletion adds ongoing maintenance costs.
