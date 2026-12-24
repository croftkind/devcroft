# AGENTS.md

Guidelines for coding agents working in `devcroft-next`.

## Core Rules

1. **Private, single-user project in active development.**
   There are no external users—only the repository owner. Optimize for clarity and fast iteration.

2. **Simplicity and clean architecture are the highest priority.**
   Choose the simplest, cleanest design that solves the actual problem. Avoid speculative abstractions, unnecessary layers of indirection, and premature generalization.

3. **No backward compatibility.**
   Never keep legacy code paths, compatibility shims, version fallbacks, or migration workarounds. When changing a protobuf contract, SQLite schema, API, or state shape, update it directly and cleanly.

4. **Break things freely when it yields a simpler architecture.**
   Breaking changes across the protocol, host storage, client, or desktop UI are explicitly acceptable if they remove complexity and make the codebase easier to reason about and iterate on.

5. **Do not overengineer for high concurrency or scale.**
   This is a local, single-user app. Do not introduce complex locking schemes, lock-free structures, elaborate backpressure/sharding, or defensive concurrency machinery for scenarios that only arise under high multi-user concurrency. Prefer simple, predictable, easy-to-debug flows.

6. **Keep the codebase lean.**
   When replacing an implementation or retiring a prototype/spike, delete the obsolete code instead of leaving dead branches or fallback paths behind.

## Repository Layout

- `crates/protocol` — Protobuf definitions and generated gRPC/prost types (`devcroft-next-protocol`).
- `crates/client` — Shared Rust client and path helpers (`devcroft-next-client`).
- `crates/host` — Local Rust host daemon, SQLite store, workspace/checkout/run/terminal services (`devcroft-next-host`).
- `desktop/` — NSH desktop application (TypeScript/React UI + Rust bridge in `desktop/src/`, excluded from the root Cargo workspace).
- `scripts/` — Preview run, packaging, and installation scripts.
- `docs/` — Architecture notes and specifications.

Devcroft plan artifacts are the source of truth for delivery and milestone plans.

## Verification

Toolchain versions (Rust `1.98.0`, Zig `0.17.0`, NSH `0.11.0`) are pinned in `mise.toml`.

```sh
# Rust workspace (protocol, client, host)
cargo fmt --all -- --check
cargo test --workspace --locked

# Coexistence & packaging script checks
mise run test-coexistence

# Desktop (from desktop/)
cd desktop && mise exec -- nsh check App.tsx && mise exec -- nsh test App.test.tsx
```
