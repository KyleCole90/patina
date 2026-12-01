# Wave 16: side-effects tail (slot 12)

2026-12-01 14:15 to 21:10 UTC. The shared request path, after `w16-side-effects.md`: page views on HTML pages, the request context headers and cookie, the browser session keys, and the throttle's cost model.

## Commits (what each closes)
- Step 1, page views (`enable_page_views` is a `settings` row, as production sets it): `ca51e314526` canvas-db gets tokio `rt` (task locals). `732e17a01c8` the 8 AssetUserAccess writers record the row they wrote. `6e2865adb11` `page_view.rs`: one layer runs `set_page_view`/`log_page_view` for every Rust-served response, so HTML pages no longer fall back. It covers `@context` (page, `get_context` course, API group, `courses#show`/`groups#show`, profile pages' `UserProfile`, autosaved when new), `asset_user_access_id`/`participated`, participate-level page views on writes, 4xx/5xx skipped, pingdom on the dashboard, pv4/log modes, redis `active_users`, and `page_views#update` plus any XHR/PUT `interaction_seconds` update. `b853fd6655b` drops 6 per-handler `page views` fallbacks. `6958cca17c6` `assignments#index` and `wiki_pages#show` logged no asset access; they do now, after render.
- Step 2, headers: `4d1be7f9640` `rust/scripts/served.py` looks the response's `X-Request-Context-Id` up in the Rust server's log (`conditional.rs` logs `request_id`; a missing header still means Rust, for old binaries). `served_codemod.py` migrated 76 scripts and `served_check.py` proves rust/proxy/rails. Then `0abd9677c18` adds `X-Request-Context-Id` (the page view's id), `X-Session-Id` and `log_session_id` (any page and any logged-in API request, as Rails loads the session), and `X-Canvas-Meta` in Rails' key order (`at dk utid o n t i r x p e f b m u y d rlr`).
- Step 4, throttle (in `0abd9677c18`, because the meta header's `u y d` and the cost come from one measurement; deps in `296b30b7787`: `libc`, `regex`): the cost is the request task's user CPU (thread `getrusage` around each poll) × `cpu_cost_weight` + SQL time (sqlx `sqlx::query` events, server tracing layer) × `db_cost_weight` + `CanvasHttp` time × `canvas_http_cost_weight`. The up-front cost is reserved while a request runs and given back before a proxy. `up_front_cost_by_path_regex` comes from `config/dynamic_settings.yml` (none in test). `inst-*` services get a `service_user_key:` bucket. `X-Canvas-Test-Reset` drops the settings cache, as in Rails.
- Step 3, `83caf5a2a32` `browser_support.rs` (the browser 6.2 gem's matchers and `config/browsers.yml`): layout pages store `browser_key`/`browser_supported` when the agent changed, in a new session if there is none, on error pages too. Unsupported browsers get Rails' warning notice.

## Gates (final build: HEAD 4899fff7298 + steps 2-4; step 1 on c41ba6224c7 + step 1)
- Gate 1: `page_view_html_diff.py` 27/27, `page_view_diff.py` 6/6, `request_context_diff.py` 16/16, `browser_key_diff.py` 6/6, `throttle_diff.py` 5/5, predecessor `http_diff.py` 13/13, `served_check.py` 4/4. Masked: timings, memory, per-run ids, which are compared as "present" or by what they point to.
- Gate 2, rust mode, 53 check-suite files (40 API, 13 selenium, incl. navigation, users, dashboard, history, auth audit): 658 examples before (base), after step 1, and after steps 2-4. The same 3 failing ids each time (`scopes_api`, `api_scope_mapper` drift).
- Gate 3: step 1 run 2710 Rust / 6 proxied, final run 2752 / 6. No page-view fallbacks are left.
- Gate 4: pv1 (no asset access or profile context) gives page views 6/20. The step-1 binary gives request context 2/16, throttle 2/5, browser keys 3/6.

## Per-request cost (500 keep-alive GETs, real cookie, 3 alternating rounds, load 30-50, so noisy)
Median of medians for base, step 1, and final. Page views off: `/api/v1/users/self` 5.27, 4.48, 5.65 ms; `/profile/settings` 11.11, 11.73, 11.71 ms, the same within the ±2 ms noise. Page views on: `/api/v1/users/self` 69.91 ms (base sent all 500 to Rails), 5.49, 5.17 ms; `/profile/settings` 13.04, 11.73, 12.94 ms. The added work is two `getrusage` calls per poll, one page view INSERT, one `user_profiles` lookup on profile pages, and a session seal when the agent changes. Rails does the same work.

## Left, with reasons
- LTI Advantage buckets: every `LtiServices` controller goes to Rails, whose middleware buckets by the token's client id, so Rust neither reserves nor judges those requests. Counting them in Rust needs `AdvantageAccessToken` validation, which is dead code until Rust serves one of those routes.
- InstAccess service tokens (`inst_access_token_authentication`): Rust doesn't authenticate InstAccess JWTs at all.
- Consul: `up_front_cost_by_path_regex` comes from `config/dynamic_settings.yml` the way Rails does without Consul. A Consul deployment would need a KV client.
- `X-Session-Id` for anonymous requests that skip `Ctx` (`/health_check`) stays absent, as in Rails.

## Cost
Rust about +2,400 lines over 9 code commits (step 1 +940/-369; steps 2-4 +1,440/-156, about 270 of them gate scripts), plus the 76-script codemod. 9 release builds of 20 to 45 min at load 30 to 55; one build ran out of the 30 min background limit. Spec samples took 25 to 70 min.
