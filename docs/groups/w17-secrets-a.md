# w17 secrets-a (slot 5)

2026-12-04. Log: /scratch/wave17-leftovers/secrets-a/LOG.md.

**`Fallback("…(encryption key|encryption_key|redis|jwt key|signing key|consul|dynamic settings)`
in rust/crates: 79 at `1749c3fef0a`, 19 after.** All `Fallback(` sites: 8692 → 8633.

## What Rails does (measured on slot 5)
- **No `encryption_key`**: Rails doesn't boot (`validate_encryption_key` raises in
  `to_prepare`). canvas-server already refused an `ENCRYPTION_KEY` under 20 characters.
  So the ~35 "missing encryption key" sites could never run.
- **No `jwt_encryption_keys`**: Rails boots. Every HTML page 500s from the layout, and
  the 500 page fails too. APIs raise only where a token gets signed: assignments and
  calendar answer 500, while discussions, modules and submissions answer 200.
- **Redis configured but refusing connections**: Rails boots and serves. Calls with
  `failsafe:` read as unset. Other calls raise `Redis::CannotConnectError`
  ("Connection refused - connect(2) for IP:PORT (redis://host:port/db)" plus its causes).

## What changed
| Commit | What |
|---|---|
| A `fdc0875d13b` | Shared: `Fallback::raised(class, message)`. Before any write, Rust answers Rails' 500 itself: `rescue_action_in_api` on /api/, otherwise `render_rescue_action`'s page with `no-cache` and the owning team. A page whose route names a context still goes to Rails, because its 500 page carries the context's `js_env`. |
| B `b591c3f0d21` | Shared: `App::encryption_keys` is an `EncryptionKeys` that is never empty, and the "missing key" sites use `.current()`. The six route-local `security.yml` parsers become `security_yml.rs`, which reads the Rails env section, follows `<<:` merges and validates like `CanvasSecurity`. A missing jwt key is one pre-write fallback, because Rails raises lazily and Rust looks the key up eagerly. |
| C `5d37bac4871` | Redis down served from Rust. CAS ticket checks and provider `debug_get` read as unset. oauth2 code and token, debug start/stop, sessionless launch and LTI launch caching raise `CannotConnectError` (`RedisClient::connect_or_raise`, `redis_client::unreachable`). The LLM summary captures the error and answers 422. The sessionless launch page no longer answers 404 when Redis is down. |
| D `3e0ac1bb2da` | `rust/scripts/fault-gate/` and `timeparse/diff.py` `CASES_DIR`. |

## The fault gate (reusable)
- `SLOT=n CANVAS_RUST_BIN=rust/target/<x>/canvas-server rust/scripts/fault-gate/run.sh FAULT SET`
  restarts the slot's Rails and Rust servers with the same fault in both.
  - FAULT `redis`: Rails mounts `redis-down.yml` (port 6390); Rust gets
    `CANVAS_REDIS_PORT`/`REDIS_PORT=6390`.
  - FAULT `jwt`: both mount a `security.yml` without `jwt_encryption_keys`.
  - FAULT `none`: no fault, as a control.
- It then runs `timeparse/diff.py` with `CASES_DIR`: seed (`seed.rb`), HTTP diff and a full
  DB row diff. Add a set to `cases.py`; add a fault as a `case` arm in `run.sh`.
- `boot.sh` checks that both servers refuse to start without `encryption_key`.
- Read who served each request from the Rust container log (`served=`).

## Gates
- **Gate 1:**
  - boot: Rails exits with "encryption key required", Rust with "ENCRYPTION_KEY must be at least 20 characters".
  - jwt: 38/38 identical. A first version that raised in Rust got 23/38 (Rust answered 500 where Rails answered 200), which is why the jwt key stays a fallback.
  - redis: 19/36 identical. The 17 diffs are identical in the `none` control run:
    - `no-store` vs `no-cache` cache headers on Rust's 302 and 403 answers (CAS redirect, oauth2 logged out, debugging refusals, API 401);
    - random oauth2 codes and verifiers.
  - Served by Rust under the fault: oauth2 token and auth 500 pages, debugging 400, LLM
    422, sessionless generate 500, CAS. Logged-out and unauthorized cases are included.
- **Gate 2** (check-suite ids, external vs rust, 0 failures each): auth_spec 34,
  authentication_providers_api 55, external_tools_api 55, admin_authentication_providers 10,
  oauth_spec 11, context_modules_api 98, discussion_topics_api 245, calendar_events_api 269.
- **Gate 4** (own target dir `/scratch/cargo/w17-secrets-a-neg`, page header fix removed):
  redis drops to 16/36, with exactly the three Rust-rendered 500 pages failing.
- write-safety `check.py`: 0.

## Left (19), and why
- `redis setex/del/set … failed`, `rate limit Redis` (12): the connection succeeded and a
  command then failed mid-request. Rails raises a different error there, and a refused
  port can't reproduce it.
- `jwt encryption key missing` (2, shared): a pre-write proxy is exact. Raising needs each
  handler to look the key up lazily, where Rails signs a token.
- `redis unavailable/error storing lti nonce` (2): Rails uses `Rails.cache`, which is a
  NullStore on the test server and a failsafe RedisCacheStore in production. Not gated.
- `jwks consul error` (1): the test env has no Consul. The gate needs a `consul.yml`
  fault arm.
- `redis connection` (2): the connect failure isn't a refused port (DNS or timeout).
- Not ported (no fallback today, but they differ under the fault):
  - JWT readers (`file_store`, `files/w16_routes`, LTI 2 verify) treat missing keys as
    "no match", where Rails raises. They also keep their own parsers.
  - `page/assets.rs` reads the jwt key itself.
  - The Rust Redis clients read `CANVAS_REDIS_*`/`REDIS_*` env, not `config/redis.yml`.
- Pre-existing diffs: the cache headers above.
- The `*_encryption_key(call)` wrappers keep returning `Result`, so that other workers'
  in-flight `?` calls still compile.
