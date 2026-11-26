# Wave 7: page-k5 (slot 1)

Start about 20:30 UTC, end 00:45 UTC (commit retries after 22:40). Opus (low effort).

## Done
- `3a70e158b2a` page: compute k5_user? exactly in the shell (shared `page/`).
  `Shell::load` used to refuse any user with an enrollment (any state) or
  admin row under a K-5 account. It now computes `K5::UserService#k5_user?`,
  `use_classic_font?` and `k5_disabled?` for users who observe no one
  (observers with links still fall back as before). `Shell::load` keeps
  refusing real K-5 users with `k5 user`; `Shell::load_k5` lets a page opt in.
  The nav header (Home / Subjects, home icon), `K5_USER`, `USE_CLASSIC_FONT`
  and `potentially_underage_user?` follow `k5_user`. Backwards-compatible: a
  page that doesn't opt in only gains users whom Rails also treats as classic
  (disabled K-5 teachers, concluded K-5 enrollments).
- `4f3a608300d` dashboard: render the K-5 dashboard in Rust (`GET /`, 197 of the
  442 `k5 user` requests at cp6). Ports the `k5_user?` branch of
  `users#user_dashboard`: widget dashboard skipped, `show_planner?`, K-5
  prefetches, `HIDE_K5_DASHBOARD_GRADES_TAB`, `SELECTED_CONTEXT_CODES`,
  `SELECTED_CONTEXTS_LIMIT`, `INITIAL_NUM_K5_CARDS` (5: `Rails.cache` is a
  null store in test), `OPEN_TEACHER_TODOS_IN_NEW_TAB`,
  `ALLOW_ELEMENTARY_DASHBOARD`, K-5 CSS/JS bundles, `k5_font`, the K-5
  student `cc_prefs` rule, `#dashboard-app-container`. Also fixes
  `prefetch_xhr_tag` to escape `&` as `\u0026` like `to_json` (the classic
  planner prefetches had the same bug). This touches slot 2's
  `routes/dashboard/page_views.rs`; the change is only the K-5 branch plus
  that escape.

## Gates (binary: HEAD 107046b85ad + both changes, private worktree)
1. `SLOT=1 rust/scripts/page-k5/http_diff.sh`: 11/11 identical (ENV and
   whole HTML after whitespace, entity and HTML-comment normalization; Rust
   drops ERB comments on the classic page too). Users: K-5 student (with a
   homeroom), K-5 teacher (selected calendar contexts), disabled K-5 teacher,
   classic-font K-5 student, student whose only course hides Grades,
   concluded K-5 student, plain student, K-5 student who never saw
   cc_prefs; plus `show_k5_dashboard` and an anonymous `/` (redirect in both).
2. k5_dashboard_admin, _teacher_todo, _student specs (50 check-suite
   examples, run per file): external 50/50, rust 50/50.
3. Gate 2 Rust log: `GET /` 116 served="rust", 1 proxied (anonymous). The
   remaining 8 `k5 user` fallbacks are `/courses/:id` (K-5 subject page).
4. Negative control not run (time).

## Remaining
- `k5 user` on `/courses/:id` (184 at cp6, K-5 subject/homeroom
  `courses#show`), `/courses` (27, K-5 courses#index), `/calendar` (9), and
  course pages under K-5 accounts (about 30). Each needs its page to opt into
  `Shell::load_k5` and port its `k5_user?` / `K5Mode` branches.
- K-5 dashboard for observers (`observer dashboard` fallback) and users with
  enabled account calendars (`k5 account calendars`: Rails reads
  `enabled_account_calendars` without ORDER BY, so it stays a fallback).
- `k5 account with course creation settings` (2), `user_profile k5
  account` (2), `courses#index invited or k5/horizon enrollment` (2).

## Notes
- Security: no authorization changes. `k5_user?` decides only layout; the
  dashboard's data comes from the same queries as `show_k5_dashboard`.
- No new dependencies. Leftovers: none.
- Rust lines added: about 200 (`git diff --stat` over both commits).
- Slowed by: shared tree not compiling (another worker's serializers edits),
  so I built in `/scratch/wt/page-k5`; guarded commits lost the HEAD race
  about 15 times (about 2 hours).
