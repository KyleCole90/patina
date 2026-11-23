# Rust port: architecture sketch

Goal: a Rust server that passes `rust/oracle/check-suite.txt` with no Rails process running, on the same Postgres schema, so it can be benchmarked against Rails.

## Two shapes considered

**A. One crate.** `canvas-rs` with `models/`, `handlers/`, `views/` modules.
Simple to start. But every swarm worker edits the same crate, every edit recompiles everything, and shared files (`routes.rs`, `models/mod.rs`) become merge hot spots.

**B. A small workspace with one owner per layer (chosen).**

```
rust/
  Cargo.toml                 workspace
  crates/
    core/      no I/O: ids, marshal codec, cookie crypto, csrf, time/json formats, errors
    db/        sqlx pool, shard routing, one file per table: row struct + queries
    policy/    permission model: roles, role overrides, per-model rules as data
    web/       axum app: request context, auth, routes, templates, api helpers
      src/routes/<group>.rs   one file per route group, owned by one swarm worker
    jobs/      worker loop on delayed_jobs
    server/    binary: config, boot, test-mode contract
```

Why B. Each piece of state has one owner. `core` and `policy` are pure and unit-testable against Ruby-generated fixtures. Swarm workers get disjoint files (`web/src/routes/<group>.rs`, `db/src/<table>.rs`), so they rarely collide. Crates build in parallel.

## Decisions

- **Queries:** runtime `sqlx::query_as::<_, Row>` with `FromRow`, not compile-time macros. No build-time DB and no shared `.sqlx` offline cache for workers to fight over. Column mistakes show up as check-suite failures.
- **Request context:** one `Ctx` per request (pool handle, shard, domain root account, current user and pseudonym, real user when masquerading, session, csrf state). Handlers take `Ctx` plus axum extractors. No global mutable state.
- **IDs:** a `GlobalId(i64)` newtype in `core`. JSON serialization honors `Accept: application/json+canvas-string-ids` through one serializer setting on the response, not per field.
- **Sessions:** Rust implements the subset of Ruby Marshal that Canvas sessions use. Gate: Ruby-generated cookies decrypt, and Rust re-encrypts them byte for byte, both directions. Decision log row: `.audit/rust-port.tsv`, phase3.
- **Templates:** minijinja, with one template per ERB view the check suite reaches. The layout and `js_env` are built by one function in `web`. Its parity gate compares the `ENV` JSON key by key against Rails for the same request.
- **Permissions:** role and role-override evaluation is data in `policy`. Per-model rules are ported per route group as the check suite needs them, each in its own `policy/src/<model>.rs`.
- **Jobs:** the Rust worker claims jobs from `delayed_jobs` with the same `FOR UPDATE SKIP LOCKED` statement. Rust-enqueued jobs carry a `!rust` handler tag so Ruby workers ignore them while the proxy is up.
- **Proxy:** in `server`, a route table of ported paths. Unported requests are forwarded to Rails. It is deleted before the final run.

## Units, in order (each ends in a check)

1. Workspace and `core`: marshal codec, cookie crypto, csrf. Check: Ruby fixture round-trip tests.
2. `db` pool and shard routing, `server` boot with the test-mode contract (`rust/docs/test-mode-contract.md`), health_check. Check: the harness's health probe passes against Rust.
3. Proxy plus auth (session and bearer token) plus `Ctx`. Check: with every route proxied, the external-mode check suite still passes (Rust in the path, Rails doing the work).
4. Layout and `js_env`, `policy` core, API helpers (pagination, errors, ids). Check: ENV parity diff on a sample of pages, plus the first small route group green.
5. Swarm by route group, sized from `rust/oracle/traffic/`.
