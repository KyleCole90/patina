# Shared backlog (parent-owned)

Cross-cutting gaps found during waves that belong to the shared request
layer, not to one group. Each needs one owner in a wave.

- **Enrollment recent activity** (found 2026-11-24, wave 3; **ported wave 4**).
  Rails' `ApplicationController` `after_action :update_enrollment_last_activity_at`
  runs `Enrollment::RecentActivity#record_for_access` on every non-4xx/5xx
  response in a course context with a context enrollment: it updates
  `enrollments.last_activity_at` and `total_activity_time` for all the user's
  enrollments in the course, throttled by Setting thresholds (2m / 10m defaults).
  Ported once in the shared layer (`crates/db/src/recent_activity.rs`,
  `crates/web/src/activity.rs`, `crates/web/src/ctx.rs`, `crates/web/src/lib.rs`)
  with differential `rust/scripts/activity/diff.sh`. `courses` can now lift its
  `update_course_activity on ping` fallback in `routes/courses/misc.rs`.
- **Remaining job-blocked fallbacks**: listed in rust/docs/groups/jobs-ruby.md;
  owners can now lift them with `canvas_jobs::ruby`.
- **`lib/api_scope_mapper.rb`**: regenerated 2026-11-23 11:09 differs from
  what the check suite was captured with; 3 scopes_api examples fail on Rails.

## Shared controller callback audit (DB & Redis writes, wave 4)

Every `ApplicationController`, `AuthenticationMethods`, `Api`, Rack middleware,
and `BaseController` `before_action` / `after_action` / `around_action` that
writes Postgres rows or Redis state:

| Callback / Layer | Writes (DB / Redis) | Check-suite observable? | Rust status |
|---|---|---|---|
| `ApplicationController` `after_action :update_enrollment_last_activity_at` (`Enrollment::RecentActivity`) | DB: `enrollments.{last_activity_at,total_activity_time}` | Yes (`courses_api_spec`, `enrollments_api_spec`, `people_spec`, parity diffs) | **Ported** (`crates/db/src/recent_activity.rs`, `crates/web/src/activity.rs`, `ctx.rs`, `lib.rs`) |
| `AuthenticationMethods#load_pseudonym_from_access_token` (`AccessToken#used!`) | DB: `access_tokens.{last_used_at,updated_at}` (10m throttle) | Via `access_tokens` rows | **Ported** (`crates/db/src/access_tokens.rs::touch`, `crates/web/src/auth.rs`) |
| `ApplicationController#get_context` -> `set_badge_counts_for` (`badge_counts_for`) | DB: `content_participation_counts` (INSERT on first HTML course/group visit) | Yes (HTML `ENV.badge_counts` + row) | **Ported for Courses** (`crates/web/src/page/context.rs::CourseShell::load`) |
| `ApplicationController` `before_action :initiate_session_from_token` | DB: `pseudonyms.{login_count,current_login_at,last_login_at,last_request_at}` via `PseudonymSession#save!` | Only on `?session_token=...` | **Fallback to Rails** (`api/mod.rs`, `page/mod.rs`) |
| `ApplicationController` `before_action :check_pending_otp` | Session destruction on non-XHR/non-JSON | Only when `session[:pending_otp]` set | **Fallback to Rails** (`api/mod.rs`, `page/mod.rs`) |
| `ApplicationController` `before_action :load_account` (`Account.default`) | DB: `accounts` INSERT if default account missing | Only on empty DB | **Fallback to Rails** (`CtxError::Unsupported`) |
| `ApplicationController` `before_action :set_page_view` + `after_action :log_page_view` (`PageView#store`, `add_interaction_seconds`) | DB: `page_views` INSERT/UPDATE when `enable_page_views != "false"`; Redis: `active_users:<5m>` when `page_views_store_active_user_counts == "redis"` | HTML specs set `enable_page_views="db"` (`users_spec`, `navigation_spec`, `new_navigation_spec`); API specs with `enable_page_views="db"` (`authentication_audit_api_spec`, `analytics_service_spec`) seed or create `PageView` explicitly | **HTML: Fallback to Rails** (`page/layout.rs:80`, `chrome.rs`, `dashboard.rs`, `inbox.rs`, `users.rs`). **API: Not ported** (unobserved in check suite; note Rails does log `GET /api/v1/*` page views when `enable_page_views="db"`) |
| `ApplicationController#log_asset_access` / `#log_api_asset_access` -> `after_action :log_page_view` (`AssetUserAccess.log`) | DB: `asset_user_accesses` (`view_score`, `participate_score`, `action_level`, `last_access`, `updated_at`) | Action-specific (71 actions pass per-action asset/category/level); check suite only seeds AUAs in `history_api_spec` | **Partial (per-group)**: `courses_rows.rs` & `groups_collab_store.rs` write directly; 4 token-API fallbacks (`courses.rs:523`, `assignments.rs:905`, `assignments/api_crud.rs:100`, `quizzes/overrides_api.rs:347`). Could lift via a shared `canvas_db` upsert helper |
| `AuthenticationMethods#load_user` -> `PseudonymSession.find_with_validation` (`Authlogic` `save_record` / `persist_by_cookie`) | DB: `pseudonyms.last_request_at` (non-NULL rows `>10m` stale on real cookies; verified no-op under `X-Canvas-Test-Pseudonym`), `session_persistence_tokens` (remember-me). (`current_login_at`/`last_login_at`/`login_count` only write on explicit login actions) | No (0 check-suite specs assert on `last_request_at` or `session_persistence_tokens`) | **Not ported** |
| Rack middleware `RequestThrottle` (+ `around_action :compute_http_cost`) | Redis: leaky-bucket `request_throttling:*` keys via Lua | No (0 check-suite specs observe Redis throttle keys or `X-Request-Cost`) | **Not ported** |
| `ApplicationController` `around_action :set_locale` / `:set_timezone` / `load_user` (`session[:user_id]`) / `after_action :discard_flash_if_xhr` | Cookie-store session only (no DB/Redis writes) | No (0 check-suite specs pass `session_locale`/`session_timezone`) | **Not ported** |
| `BaseController`s (`AuditorApiController`, `CoursePacing::PacesApiController`, `SubmissionsBaseController`, `DownloadsBaseController`, `PreviewsBaseController`, `ProvisionalGradesBaseController`, `Login::OAuthBaseController`) & `Api` (`lib/api.rb`) | No direct DB/Redis writes in base filters (`DownloadsBaseController`/`PreviewsBaseController` call `require_context`, covered above; `Login::OAuthBaseController#run_login_hooks` is a no-op in OSS; `Api` has no filters) | N/A | **Audited (none needed)** |
