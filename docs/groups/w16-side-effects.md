# Wave 16: side-effects (slot 12)

2026-12-01 10:10 to 13:50 UTC. Per-request Rails work that no check-suite spec observes, now done by Rust-served requests too.

## Commits (what each closes)
- `62b5cf12ae4` web: tokio `io-util` feature (no new crate).
- `08b4e2ea2e7` `RequestThrottle` (`web/src/throttle.rs`, `db/src/request_throttle.rs`): same `increment_bucket.lua`, `request_throttle.*` settings (cached 30 s, as Rails caches `Setting`), client ids token/user/session/tool/ip, block/approve lists, `custom_settings`, `oauth_client_configs` overrides, `X-Request-Cost`/`X-Rate-Limit-Remaining`, 403 (or 429) "Rate Limit Exceeded". Redis down: no counting, retried after 30 s.
- `b01d69bb7ff` `pseudonyms.last_request_at` (Authlogic 10-minute threshold; NULL stays NULL, as Rails' `update_all` leaves it).
- `8c7bdb99379` `session_sync.rs`: `session[:user_id]` for cookie sessions, `discard_flash_if_xhr`, `X-Canvas-User-Id`/`X-Canvas-Real-User-Id`; `?session_locale`/`?session_timezone` go to Rails before any work.
- `2c9a951c788` proxy sends `X-Forwarded-For`. Found by the page view gate: Rails saw every proxied request as the Rust server, so `remote_ip` was wrong and all anonymous proxied traffic shared one `ip:` throttle bucket.
- `55aa3c5e86f` Rust `page_views` rows get `controller`/`action` (`route_actions.rs`, from `docs/route-actions.tsv`), `session_id`, `remote_ip`.
- `1fc7d655aa6`, `f3f2857f13e` gate scripts (`rust/scripts/side-effects/`).
- Shared files touched: `api/mod.rs`, `ctx.rs` (`request_clock`, user slot), `session.rs` (`user_id` field), `auth.rs`, `proxy.rs`, `lib.rs`, `db/src/lib.rs`, `db/src/pseudonyms.rs`.

## Gates (final build = HEAD 9b3968019e1 + these commits)
- Gate 1 `http_diff.py` 13/13 (throttle keys and TTL, headers, full-bucket 403 body, `last_request_at` stale/fresh/NULL, session `user_id`, XHR and plain flash, `session_locale`, user id header), all Rust-served. `page_view_diff.py` 6/6 (Rails vs Rust rows, cookie and token). Masked: cost values (timings; presence compared), remaining rounded, per-run ids.
- Gate 2, rust mode, 46 check-suite files (40 API, 6 selenium), before (baseline binary) and after: 540 examples, the same 24 failing ids both times (`diff` empty).
- Gate 3 (gate 2 run): 1884 `served="rust"`, 11 proxied; 1 of those is the new `session_locale` hand-off.
- Gate 4: baseline binary on `http_diff.py`: 2/10 identical.

## Per-request cost (500 keep-alive GETs, real cookie, load average ~25, so noisy)
Base vs final, three alternating runs each: `/api/v1/users/self` median 4.50 vs 4.79 ms; `/profile/settings` 10.64 vs 11.42 ms. About +0.3 to +0.8 ms: two Redis `EVAL`s, one no-op `UPDATE`, one cookie open. Rails does the same work.

## Not ported (reasons)
- Remember-me cookie login (`persist_by_cookie`): i18n-auth owns it this wave.
- Throttle: no transient `up_front_cost` reservation while a handler runs (Rust can't know in advance whether it falls back), so only concurrent bursts differ. Cost = handler wall time × `cpu_cost_weight`. LTI Advantage JWT and `inst-*` service clients aren't throttled in Rust. Consul `up_front_cost_by_path_regex` isn't read.
- Page views: `context_*`/asset columns, `interaction_seconds` updates (fall back), HTML pages (fall back when enabled); `browser_key`/`browser_supported` session keys.
- `X-Request-Context-Id`, `log_session_id` cookie, `X-Canvas-Meta`: every parity script uses the missing context id header to detect Rust-served responses. Kyle decides.

## Cost
Rust +895 lines over 8 commits (incl. ~300 lines of scripts). 6 release builds at 10 to 30 min each under load. The commit queue was 40 to 58 requests deep, and one `lib.rs` conflict needed a rebase.
