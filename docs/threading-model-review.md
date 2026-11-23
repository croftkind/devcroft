# Workspace threading model review

P1 can start with an empty Devcroft Next database. Earlier review passes assumed that development builds had to preserve old conversations, writer leases, and checkpoints. The project can discard those databases, so those upgrade findings are closed. A host restart on the same schema still needs to recover the work recorded there. [P1 schema](threading-model.md#7-p1-sqlite-schema) · [Restart rules](threading-model.md#crash--restart-semantics)

## Checkpoint identity on retry

A retry in a newly created database can still produce the wrong review input. The current Git ref and database conflict key identify a run and repository. If the first attempt fails and a second succeeds, both captures target the same ref and row. P4 selects by completed attempt, so an unchanged first-attempt ID can cause it to skip the successful checkpoint and fall back to the task base. [Ref creation](../crates/host/src/checkouts.rs#L535) · [Checkpoint upsert](../crates/host/src/store.rs#L1659) · [P4 selection](threading-model-p2-p4.md#p42-snapshot-source-pinning--isolation)

I recommend keying the checkpoint row by attempt and repository and including the attempt ID in the Git ref. Verify this on a fresh database with one failed attempt followed by a successful retry that writes different content. The reviewer should receive the exact tree produced by the successful attempt.

## MCP adapter fallback

The contract requires credential rotation and native tool-call correlation, then specifies a fallback for adapters that lack both. Clarify which mode an adapter uses when it supports only one capability. [MCP contract](threading-model.md#per-thread-session-tokens-attempt-bound-mutations--reconnect-fencing)
