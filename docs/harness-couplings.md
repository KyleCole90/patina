# Harness couplings: what assumes the app runs in the test process

Goal: run the frozen oracle (`spec/selenium/**/*_spec.rb`, `spec/apis/**/*_spec.rb`, unchanged)
against an out-of-process HTTP server (Rails now, Rust later) that shares the test's Postgres.
This lists every way the suites rely on running in the same Ruby process as the app, where the
harness sets it up, how many oracle files lean on it, and the smallest harness-only fix.

Counts are spec *files* that match a grep, from `rust/docs/harness-couplings-count.sh`
(rerun it; `--list <key>` prints the files). Totals are 516 selenium and 163 API files. A grep
match is an upper bound: a file that stubs something may still pass out of process.

## The shape of the fix (four harness pieces)

1. **Front proxy.** Keep the in-test Puma (`SpecFriendlyWebServer`) and its request gate. Swap
   the app it serves for a reverse proxy to the external server. The gate, mutex, and asset
   serving all keep working, and the proxy is where per-request test signals get injected.
2. **HTTP-backed integration session for API specs.** Override `get/post/put/patch/delete`,
   `response`, `follow_redirect!`, `host!`, `https!`, and `cookies` in `type: :request` groups so
   they send real HTTP with `Host: www.example.com` and wrap the reply in a real
   `ActionDispatch::TestResponse`, so the existing matchers keep working.
3. **Committed data instead of one shared transaction.** Turn transactional fixtures off,
   include `Onceler::Noop` (already in `spec/support/onceler/noop.rb`, unused) so
   `before(:once)` runs as `before(:each)`, and truncate after each example with the existing
   `TestDatabaseUtils.truncate_all_tables!`.
4. **Server test-mode contract.** This is a short list of request headers and boot config
   (tables C and D). The Rails server gets it from a harness file it loads at boot (for example
   `RUBYOPT=-r./spec/out_of_process/server_test_mode.rb`). The Rust server has to implement the
   same list. It is the only change on the server side.

## A. Couplings the harness can absorb

| # | Coupling | Set up at | Files sel/api | Smallest harness-only change |
|---|---|---|---|---|
| A1 | Selenium boots the app in-process: Puma thread running `CanvasRails::Application` | `spec/selenium/test_setup/selenium_driver_setup.rb:380` `start_webserver`, `:389` `base_rack_app`, `:478`; `spec_friendly_web_server.rb:39` | 506/0 (every file with `include_context "in-process server selenium tests"`) | Have `base_rack_app` (`:389`) return a rack reverse proxy to `ENV["CANVAS_APP_URL"]`. Keep `spec_safe_rack_app` and `rack_app` (`:402`, `:432`) as they are. Forward the `Host` header unchanged so the server builds URLs with the proxy's ip:port. |
| A2 | Request gate and mutex across example boundaries (`allow_requests!`/`disallow_requests!`, `request_mutex`) | `selenium_driver_setup.rb:402-475`; `common.rb:90,146` | 506/0 | Nothing more once A1 is in: the gate already wraps the proxied call. Truncation (A4) has to run after `disallow_requests!` has drained. It does if it lives in a `config.after`, which runs after the group's `after`. |
| A3 | Test thread and server share one DB connection, serialized by `SynchronizeConnection` | `common.rb:61-70` prepend at `:123` | 506/0 | Keep the prepend. It now serializes test queries against proxied requests through the same mutex, which preserves today's ordering. Delete it only if it causes flakes. |
| A4 | Transactional fixtures: the server cannot see uncommitted rows | `spec/spec_helper.rb:431`; raises at `:531`, `:542`, `common.rb:114` | 516/163 (all) | `use_transactional_fixtures = false`, drop the three `raise` guards, and `TestDatabaseUtils.truncate_all_tables!` (`spec/support/test_database_utils.rb:121`) in `config.after`. To make it cheaper, truncate only `connection.non_empty_tables` (`config/initializers/postgresql_adapter.rb:394`). The cost is a guess until measured. |
| A5 | Onceler `before(:once)`/`let_once` replay through savepoints | `spec_helper.rb:443`, `:535` | 303/124 | `config.include Onceler::Noop` (`spec/support/onceler/noop.rb`) turns once into each. It stays correct and gets slower. The `create_session` onceler guard (`login_and_session_methods.rb:22`) still applies. |
| A6 | `SpecTransactionWrapper` wraps each controller action in a savepoint | `spec_helper.rb:120-137` | all | Drop it out of process. With committed data the server commits normally, and the wrapper already committed on non-DB errors. |
| A7 | Selenium login stub `allow_any_instance_of(PseudonymSession).to receive(:record)` | `spec/selenium/test_setup/common_helper_methods/login_and_session_methods.rb:21-36` | 461/0 | Have `create_session(p)` record `p.id`. The front proxy then sends `X-Canvas-Test-Pseudonym: <id>` on every request until `destroy_session` (contract C1). That gives the same meaning, logged in as `p` with no login side effects, and no extra page load. |
| A8 | API `user_session(user)` stubs `PseudonymSession.find` with an `instance_double` pseudonym that is not in the DB | `spec/factories/pseudonym_session_factory.rb:21-61` | 0/20 | Find or create a real pseudonym for `user` and send it through C1. Examples that assert the double's fake fields (`unique_id`, `sis_user_id "U001"`) will diverge. Exclude those from the differential run (see E). |
| A9 | API `raw_api_call` goes through the Rails integration session; implicit `@user` token auth | `spec/apis/api_spec_helper.rb:101-120` | 0/128 call `api_call`; 0/106 read `response`; 0/39 call verbs directly | Piece 2 above. Token minting (`access_token_for_user`, `:92`) writes committed rows that the server can verify, as long as it shares `security.yml` (D3). Route recognition (`params_from_with_nesting`, `:131`) stays test-side. |
| A10 | `allow_any_instantiation_of(p).to receive(:works_for_account?)` inside the helper | `api_spec_helper.rb:84`, `:115` | 0/128 | Drop it. `p` comes from `SisPseudonym.for(@user, account)` or is created in `account`, so the stub should be a no-op. That is inferred, so let the differential run confirm it. |
| A11 | `opts[:domain_root_account]` becomes a stub on `LoadAccount.default_domain_root_account` | `api_spec_helper.rb:118` | 0/6 | Send `X-Canvas-Test-Domain-Root-Account: <id>` (C4). OSS Canvas has no host-to-account lookup, so the `Host` header cannot carry it. |
| A12 | `cookies`, `session[...]`, `request.env/headers` after a call | integration session | 0/5 | A cookie jar in the HTTP client, plus `session` decoded from the `EncryptedCookieStore` cookie with the shared secret (D2). `request` is a struct of what was sent. |
| A13 | In-process cache and global state reset per example (`reset_all_the_things!`): LocalCache, special accounts (`Account.default`, `site_admin`), Setting, HostUrl, Notification, AdheresToPolicy, Folder paths, DynamicSettings, MultiCache, PluginSetting, RequestStore | `spec_helper.rb:495-519`; Notification hook `:523` | all. Writes that a server cache shadows: feature flags 213/43, `Account.default` 163/62, site admin 108/39, `Setting.set` 22/11 | Send `X-Canvas-Test-Reset: 1` on every request (C2). The server clears that list before handling it. It has to be per request, not per example, because `Setting.set` and flag flips happen mid-example. Benchmark runs leave it off. After each truncate, create `Account.default` and `Account.site_admin` in the harness so neither process races to create them. |
| A14 | Cookie secret rotated per example; forgery protection stubbed on | `common.rb:108` (`EncryptedCookieStore.test_secret`), `:109` and `api_spec_helper.rb:103` (`enable_forgery_protection`, `spec_helper.rb:783`) | 506/128 | Use a fixed cookie secret shared with the server (D2), and clear browser cookies in the `append_before`. Send `X-Canvas-Test-Forgery: 1/0` to match what the in-process stub would have set (C3). The test env default is off (`config/environments/test.rb:42`). |
| A15 | HostUrl stubbed to the proxy's ip:port; `CANVAS_CDN_HOST` env set before boot | `common.rb:119`; `selenium_driver_setup.rb:381`; cleared at `common.rb:268` | 506/0 (14 name HostUrl) | Boot the selenium server with `HostUrl.default_host` and `file_host` set to the proxy address, and with `CANVAS_CDN_HOST` (D4). Fix the proxy port through env so the server can be booted first. The API server keeps `domain.yml` test (`localhost`), so it is a separate boot. |
| A16 | Time travel: `Timecop` and `travel_to` move test-process time only | `Timecop.safe_mode` `spec_helper.rb:574`; Selenium wait patch `selenium_driver_setup.rb:487` | 28/20 | When `Timecop.travelled?` or `frozen?` is true, the proxy and HTTP client send `X-Canvas-Test-Now: <iso8601 usec>` and `X-Canvas-Test-Time-Frozen: 0/1` (C5). The Rails boot file wraps each request in `Timecop.travel` or `freeze`. |
| A17 | `run_jobs`/`run_job` drain delayed jobs in the test process | `spec_helper.rb:936-946` | 30/21 | No change. Jobs the server enqueues are committed, so the test-process worker sees them. The server must still run `delay_if_production` work inline, as test env does (D6). |
| A18 | Redis flushed only when the *test process* used it (`TrackRedisUsage`) | `spec_helper.rb:589-608` | 0/2 explicit, but all files are exposed | Flush every example (drop the `redis_used` check), because server use of Redis is invisible to the test process. Share the `redis.yml` URL and `PARALLEL_INDEX` db (D5). |
| A19 | Attachment storage: local `tmp/files` under `Rails.root`; S3 and Vault config stubbed | `config/file_store.yml.example` test; stubs `spec_helper.rb:582-585` | 41/26 | Share the `tmp/files` path (same mount in Docker). The server uses the attachment_fu path layout and local storage. Load the same `StubS3`/`StubVault` config at server boot (D7). |
| A20 | Mock LTI tool is an app controller (`app/controllers/test/mock_lti_controller.rb`) reached at `/test/mock_lti/*` | `config/routes.rb:29-33`; `test_only_routes.rb` | 2/0 | The front proxy routes `/test/*` to an in-test-process `CanvasRails::Application`. It is a fixture tool, not the app under test. |
| A21 | Random per-example InstAccess and JWT keys stubbed in-process | `spec/support/inst_access_env.rb:20-31`; `gems/canvas_security/lib/canvas_security/spec/jwt_env.rb` | 0/2 | Make the keys fixed per suite in those shared contexts (not spec files) and hand them to the server at boot (D3). |
| A22 | ErrorReport-to-exception hook for request specs | `spec_helper.rb:639-647` | API, all | No change. It reads committed `error_reports` rows. |

## B. Already harmless or out of scope

| Item | Why it needs nothing |
|---|---|
| Sharding (`specs_require_sharding`, 4/34) | `has_sharding?` is false in OSS (`spec/sharding_spec_helper.rb:24`), so these examples already skip. |
| `Message.last` and notification assertions (9/3) | Messages are DB rows the server commits. `ActionMailer` deliveries: 0 files. |
| `.reload` and DB assertions after UI actions (118/81) | They read committed rows. |
| Pure-Ruby API files with no HTTP (15, e.g. `spec/apis/swagger/*`, `v1/course_json_spec.rb`) | They never hit the server. They pass either way and say nothing about the port, so leave them out of the oracle score. |
| Static assets `/dist`, `/fonts`, `/images`, `/javascripts` | Served from `public/` by `rack_app` (`selenium_driver_setup.rb:432`) before the proxy. Keep them out of the benchmark too. |
| Factories, `Account.default` in the test process, url helpers | The test process still loads Rails for data setup. Only the server moves out. |

## C. Server test-mode request headers (the contract)

Honor these only when the server is booted in test mode with a shared token. Nothing else
changes per request.

| # | Header | Meaning | Replaces |
|---|---|---|---|
| C1 | `X-Canvas-Test-Pseudonym: <id>` | Treat the request as an authenticated session for this pseudonym | A7, A8 stubs |
| C2 | `X-Canvas-Test-Reset: 1` | Clear the process caches listed in A13 before handling | A13 |
| C3 | `X-Canvas-Test-Forgery: 0/1` | Turn CSRF verification off or on for this request | A14 |
| C4 | `X-Canvas-Test-Domain-Root-Account: <id>` | Override the domain root account | A11 |
| C5 | `X-Canvas-Test-Now`, `X-Canvas-Test-Time-Frozen` | The request's clock | A16 |

## D. Server boot config both servers must match

| # | Config | Source of truth |
|---|---|---|
| D1 | Same DB per parallel worker, autocommit, no test transaction | `config/database.yml` test |
| D2 | Fixed session cookie secret, `encrypted_cookie_store` | `config/session_store.yml` test, plus the A14 secret |
| D3 | `security.yml` encryption key (so test-minted access tokens verify), DynamicSettings fallback, fixed InstAccess and JWT keys | `config/security.yml`, `config/dynamic_settings.yml`, A21 |
| D4 | HostUrl default/file host, `CANVAS_CDN_HOST` (selenium boot only) | A15 |
| D5 | Redis URL and db index, null cache store | `config/redis.yml` test, `config/environments/test.rb:53` |
| D6 | Test-env behaviors: `delay_if_production` runs inline, UTC default time zone (`spec_helper.rb:529`), `TermsOfService.skip_automatic_terms_creation` (`:515`), `LiveEvents` context cleared | `config/environments/test.rb`, `spec_helper.rb` |
| D7 | Local file store at the shared `tmp/files`, `StubS3`/`StubVault` config | A19 |

## E. Cannot be satisfied without editing spec files: exclude and list

These examples change server behavior with Ruby objects that live only in the test process.
No header can carry an arbitrary `allow(Foo).to receive(:bar)`.

| Coupling | Where | Files sel/api | Typical targets |
|---|---|---|---|
| RSpec stubs and expectations on app code (`receive`, `have_received`, `and_wrap_original`) | spec bodies, plus helpers: `spec/selenium/helpers/google_drive_common.rb:34-45`, `assignments_common.rb:140`, `context_modules_common.rb:86`, `sis_grade_passback_common.rb:149`, `test_setup/common_helper_methods/other_helper_methods.rb:26` (`stub_kaltura`), `spec/apis/file_uploads_spec_helper.rb:185-565` (`CanvasHttp`, `Aws::S3`) | 69/76 | `Services::PlatformServiceGradebook`, `CanvasKaltura`, `OutcomesApiController`, `Api::V1::Assignment`, `SubmissionLifecycleManager`, `InstStatsd`, `Auditors`, `PeerReview::*`, `InstFS`, `BroadcastPolicy`, `feature_enabled?` |
| `allow/expect_any_instance_of`, `any_instantiation_of` | spec bodies | 17/42 | a subset of the row above |
| `stub_const` | spec bodies | 7/9 | `Api::MAX_PER_PAGE`, `ApiScopeMapper`, `PageViewsController::PAGE_VIEWS_MAX_PER_PAGE`, `Net::HTTP` |
| `enable_cache`/`specs_require_cache` swap `Rails.cache` and `MultiCache` in-process | `spec_helper.rb:738-779` | 6/11 | caching behavior asserted through requests |
| WebMock `stub_request`, `MockStaticSite` (they stub the test process's outbound HTTP, not the server's) | `spec_helper.rb:87-97`; `spec/support/mock_static_site.rb` | 2/2 | external fetches |
| `s3_storage!`, `local_storage!` stubs, InstFS stubs | `spec_helper.rb:911-933` | 2/4 | storage backend switch |
| `override_dynamic_settings` | `spec_helper.rb:813` | 1/0 | per-example config |
| `controller.` and `assigns(...)` after a request (no controller object exists out of process) | integration session | 0/11 | `controller.assignment_json(...)` used to build expected JSON |

Union of these patterns: **160 files (83 selenium, 77 API)**, from
`harness-couplings-count.sh --list excluded`. That is an upper bound. Many stubs only touch
test-side calls, and those examples still pass.

**Get the exact list by running both modes on Rails.** Run the oracle twice on the same Rails
code, once in-process as today and once out-of-process through the four pieces. An example that
passes in-process and fails out-of-process depends on a coupling no harness can carry. Check
that set against the union above and freeze it as the exclusion list (examples, not files).
Rails out-of-process is also the baseline the Rust run gets compared to, so this run is needed
anyway.

## Ranking by files affected (sel+api)

| Rank | Coupling | Files | Outcome |
|---|---|---|---|
| 1 | Transactional fixtures and shared connection (A4, A6) | 679 | harness (truncate) |
| 2 | In-process Puma, request gate, cookie secret, forgery, HostUrl (A1-A3, A14, A15) | 506 sel + 128 api | harness + C3, D2, D4 |
| 3 | Session login stubs (A7, A8) | 490 | harness + C1 |
| 4 | Onceler savepoint replay (A5) | 427 | harness (`Onceler::Noop`) |
| 5 | Server caches over DB writes (A13) | 256+ | harness + C2 |
| 6 | API integration session (A9, A12) | ~150 api | harness |
| 7 | Server-side RSpec stubs, any_instance, stub_const (E) | 145 (overlapping) | **exclude** |
| 8 | Attachment file store (A19) | 67 | shared mount, D7 |
| 9 | In-process job drain (A17) | 51 | none |
| 10 | Timecop and travel (A16) | 48 | harness + C5 |
| 11 | Sharding | 38 | already skipped |
| 12 | `enable_cache` (E) | 17 | **exclude** |
| 13 | `controller`/`assigns` (E) | 11 | **exclude** |
| 14 | `domain_root_account:` (A11) | 6 | harness + C4 |
| 15 | S3, InstFS stubs (E) | 6 | **exclude** |
| 16 | WebMock, MockStaticSite (E) | 4 | **exclude** |
| 17 | Mock LTI routes (A20), InstAccess/JWT keys (A21), Redis (A18) | 2 each | harness |
| 18 | `override_dynamic_settings` (E) | 1 | **exclude** |

## Open risks (inferred, not run)

- Cost of truncating every example with `before(:once)` unrolled. Measure one worker before
  committing to it. If it is too slow, the fallback is a Postgres proxy that pins every server
  connection to the test's backend, rewrites `BEGIN/COMMIT/ROLLBACK` to savepoints, and turns
  off named prepared statements. It keeps transactions and onceler, at the cost of a custom
  wire proxy.
- Running the C2 reset on every request makes the Rails oracle run slower. Benchmarks must run
  without the test headers.
- In A8 and A10, real pseudonyms replace the doubles and stubs, so a few examples may diverge.
  The run in both modes catches them.
