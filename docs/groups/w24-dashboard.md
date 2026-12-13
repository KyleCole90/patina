# Wave 24: dashboard, planner, activity stream

Owner: w24-dashboard (slot 16). Area: `routes/dashboard.rs` and
`routes/dashboard/{activity,cards,page_views,planner}.rs`.

## Result

- Landed in 5ccd2f1f97a ("dashboard: port 16 fallback sites"; the real
  count is 18).
- `Fallback(` sites in the area: 55 at dbbdce41e99, 37 now.

| File | Before | After |
|---|---|---|
| `dashboard.rs` | 1 | 0 |
| `dashboard/cards.rs` | 1 | 0 |
| `dashboard/planner.rs` | 5 | 3 |
| `dashboard/activity.rs` | 18 | 13 |
| `dashboard/page_views.rs` | 30 | 21 |

- Proxied requests in the check suite: cp23 had none in these controllers, and
  gate 2 found none either. The removed sites only fire on inputs the suite
  does not send: SIS ids, odd asset strings, French users, Kaltura comments,
  moderated grading counts, and module overrides.

## What changed

- **Ids.** These now follow Rails id handling: `api_find` (SIS ids for users,
  courses and groups), `Model.find`, and `where(id:)` casts. An overflowing id
  raises ActiveModel's RangeError. `parse_asset_string` keeps a nil id. Planner
  override show, update and destroy cast "1abc" to 1, as a relation `find`
  does.
- **Recent feedback sidebar.** Added the Kaltura thumbnail (via
  `files::kaltura_config`), RQD forced letter grades, A2 submission links,
  SubAssignment titles, truncated comment text, and the observer check icon.
- **Localized dashboard.** Invitations, announcements, the new course form and
  menu subtitles are now localized. Announcement attachment URLs are tagged
  (`AttachmentLocationTagger`). The sidebar and stream items partials are
  English-only templates, so they are guarded with `english()`; before this
  they silently rendered English.
- **Planner.**
  - `all_ungraded` handles nil/`+`, the 403 cases, and its `user_` contexts.
  - Notes treat a lone nil course as `any?` does.
  - A note update that changes nothing writes nothing.
  - A duplicate override returns AR's errors JSON.
  - An override update that changes nothing writes nothing.
  - Override create and update sync must_mark_done module requirements, via the
    new `modules::progression::sync_module_requirement_done`.
- **Todo.**
  - Grading counts cover moderated assignments: submissions already resolved by
    graders are excluded.
  - Temporary enrollments count only while their state is active.
  - Ungraded quizzes in jsonapi format are supported.
- **Headers.** The sidebar and `/dashboard` follow Rails `cache_buster`. A
  logged-out XHR gets 401 "Unauthenticated".
- **ERB escaping.** The dashboard partials now escape `'` as `&#39;`.
- **Course creation permission.** `create_courses_right` counts every
  non-deleted enrollment, as `Enrollment.active` does.

## Gates

- **Gate 1.** Harness: `rust/scripts/w24-dashboard`, sets main, writes,
  kaltura, brand and todo. Every case matches except one: `all_ungraded` with
  `context_codes[]=course_` returns 500 on both servers, but Rails sends
  `max-age=0, private, must-revalidate` because `stale?(etag:)` ran first, and
  Rust sends `no-cache`. Matching it would mean rendering the error by hand.
- **Gate 2.** 22 spec files (the dashboard, planner, k5, stream items, todo,
  users, favorites and nicknames APIs). The failures in Rust mode are exactly
  the examples that fail with Rails alone: history 6, todo_items 6,
  media_objects 2, dashcards 1, users_api 12.
- **Gate 4.** The mutant skipped the module-done sync. Gate 1 flagged the
  `context_module_progressions` rows.

## Left, and why

- **Multi-shard → shell/auth.** `activity_stream cross-shard`,
  `dashboard_stream_items cross-shard`, `K5 multi-shard`.
- **Rows only direct SQL can produce.** Rails raises on these, so porting the
  raise is all that is left:
  - `activity_stream dt context` ×3 and `dt asset_id`
  - `activity_stream conv asset_id`
  - stream items conversation author, unknown context_type, `asset_id` ×2, and
    assignment `context_id`
  - planner note with an unknown linked type, or linked without a course
  - anonymous peer review without `anonymous_id` (non-A2 path)
  - sub_assignment / peer review sub_assignment without a parent ×5
  - checkpoint with no required count or an unknown tag ×2
- **Sidebar to-do list items.** Ungraded quizzes, peer reviews, peer review
  sub-assignments (and their `due_at` ties), moderation rows (the Rails scope
  has no ORDER BY, so row order is heap order), and the coming-up context. Each
  item is a hand-rendered English partial, so this is a large port. It is the
  next piece of work in this area.
- **External page views service.** `pv4 page views service`.
- **AssetUserAccess display_name repair.** This needs a generic
  `Context.find_asset_by_asset_string` and an `update_attribute` write.
- **Other.**
  - activity stream checkpoint or non-course submission
  - topic `can_unpublish` without a submission_type
  - submission not rendered
  - todo grading assignment row and todo quiz row (races)
  - `dashboard_view` non-API bearer auth (auth)

## Notes for other areas

- **files.** `kaltura_config` accepts plugin settings with symbol keys, but
  Rails raises on them. The gate-1 seed uses string keys.
- **courses.** `courses/home_html.rs` builds its own
  `CREATE_COURSES_PERMISSIONS`. It should use `Enrollment.active` (not deleted)
  semantics, as `dashboard::create_courses_right` now does.
- **build.** `cargo check` without `LIBZ_SYS_STATIC=1` reruns libz-sys and
  leaves it linking zlib dynamically, which breaks the next gate build with
  `cannot find -lz`. Set both `CC_x86_64_unknown_linux_musl=gcc` and
  `LIBZ_SYS_STATIC=1` for every cargo command.
