# Wave 9: discussions-pages (slot 10)

Timeboxed to about 2 hours; ~12-minute release builds.

## Done
- `discussion_topics#show unauthorized redirect` (17 at cp8). Commit 61950993d29
  "discussions: redirect users who can't read a topic". A logged-in user who
  can't read the topic, or a student on an announcement hidden by
  `lock_at`/`unlock_at`, now gets Rails' `flash[:error]` (written into the
  session cookie) and a 302 to `/courses/:id/discussion_topics` or
  `/announcements`, with `Cache-Control: no-store` and `Pragma: no-cache`.
  Gate 3 run: 19 topic-show 302s served by Rust, 0 show fallbacks.

## Gates
1. `rust/scripts/discussions-pages/http_diff_show_redirect.sh` (setup
   `setup_show_redirect.rb`): 5 of 5 identical (status, content-type,
   cache-control, pragma, Location). For each redirect, the flash in each
   side's Set-Cookie is checked by rendering Rails' topic list with that cookie.
   The cases: a student on an unpublished topic, a future announcement and a
   locked announcement, plus 200 controls (a student on a published topic, a
   teacher on an unpublished one).
2. `both-modes.sh --only "external rust"` on the 91 check-suite ids of
   announcement_permission_spec (27) and discussion_permission_spec (64):
   external 91/0 failures, rust 91/0 failures.
3. Rust log for the rust-mode run: 469 served="rust", 38 proxied (31
   `GET /courses/:id/discussion_topics` 401 = index unauthorized HTML, 5
   `/courses/:id`, 2 `/announcements`).
4. Negative control: not run (time).

## Left (largest first)
- `api_user_content` (63) lives in `serializers/src/course.rs` (syllabus_body),
  the courses area.
- `discussion_topics#index unauthorized HTML` (32), plus the announcements,
  show, edit and insights unauthorized pages. Each needs Rails'
  `shared/unauthorized` rendered in the full layout: 401, crumbs cleared,
  `store_location` (session `return_to`), the public-course and
  pending-enrollment messages, and `send_broken_content!`. No shared renderer
  exists yet. This is shared `page/` work.
- `api_user_content url/media rewrite` (27), `#show mobile_embed` (25), group
  HTML shells (announcements 25, topics show 22, index 20, new 11),
  `update assignment params` (14).

## Security notes
The redirect runs at the point where Rails redirects: after the course read
check, the group-topic redirect and the topic read and visibility checks.
Anonymous users and users without course read access still fall back.
No authorization was widened.

## Cost
Rust: +38/-2 in `routes/discussions/pages.rs`. No shared-file changes (it
reuses `modules::redirect_302` and `session_cookie`). Slowed by: the shared tree
not compiling (another worker's `gradebook/rubrics.rs`), so I built from a
private worktree.
