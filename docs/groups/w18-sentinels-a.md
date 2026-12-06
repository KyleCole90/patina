# w18 sentinels-a

Slot 11. The family: the 736 sentinel (617) and unreachable (119) tags in
`sites/sentinels-a.tsv`, from `web/src/api/*` to `routes/graphql/ops_inbox_outcomes.rs`.
I read the Rails action for every site I swapped. Where Rails answers
differently, the site stays a Fallback.

## Counts

Net `Fallback(` change across my commits: -235. Before them (base 7e65e79fcae)
the tree had 7,813; after my last commit the tip has 6,914, which includes the
other workers' commits. Upstream had already swapped part of the auth, files and
graphql sites before I rebased, so those areas count less than in my worktree
(2,594 -> 2,348 in the 85 touched files).

| commit | area | Fallback( |
|---|---|---|
| 37437ce3959 | shared: api, auth.rs, file_store, page layout | -5 |
| 8b9a4dd9040 | gate scripts (rust/scripts/sentinels-a) | |
| c48b04cce56 | assignments | -41 |
| 9c9c9d4133f | calendar | -8 |
| dbe5bacb0eb | courses | -39 |
| 378a6863773 | dashboard | -3 |
| a5a3b600b78 | discussions | -17 |
| 921a3bde88f | enrollments | -9 |
| d6974ff6560 | eportfolios | -4 |
| 36d1ec01610 | gradebook | -8 |
| a61e19c47a6 | a11y, context_pages, dev_keys, flags, grading | -12 |
| 932a4d1b58e | accounts | -33 |
| d65ee3927ee | auth | -26 |
| 30ae69908c5 | files | -4 |
| 2038e634df7 | graphql | -26 |

## What changed

- **Shared (`api/mod.rs`)**: `Fallback::nil_method(m)` is Ruby calling `m` on
  `nil` (a missing param) before any write. It is `Fallback::raised("NoMethodError",
  "undefined method 'm' for nil")`. Callers: assignment group and eportfolio reorder
  (`split`), course locks (`split`), push_token (`downcase`), summary feedback
  `_action` (`to_sym`), gradebook column_order (`to_unsafe_h`), dashboard_positions
  (`each`), unknown course tab (`with_indifferent_access`), ignore of a missing
  asset (`ignores`).
- **`raised::db_err`**: 17 `.map_err(|_| Fallback(..))` sites were swapped by the
  codemod `rust/scripts/sentinels-a/dberr.py` (a one-shot; its paths are
  my old worktree). Also `CtxError::Db` in `auth::can_masquerade`, the
  feature_flags `From<EvalError>`, and the devKeys flag check.
- **LOGIN_REQUIRED**: `before_action :require_user` is app-wide
  (application_controller.rb:87) unless a controller skips it. Sites: account
  notifications, account web update, sub_account show, assign_peer_review(s), quiz
  publish, provider debugging, test_ldap, auth providers page, notebook,
  self_unenrollment, dashboard_view, announcements, terms, eportfolio show,
  change_gradebook_version, grading pages, and courses#update/reset_content.
- **unauthorized_at / not_found_at** with the Rails context: Account for notifications,
  web update, provider debugging, terms, and theme_editor. The 401 pages there set
  `page_no_cache`. Course for peer reviews, youtube migration, rubric_data, usage,
  limit_user, and self_(un)enrollment.
- **method_override_or_no_route** on 21 POST dispatchers, where Rails has no POST
  route for the path.
- **Unreachable branches removed**, each with the line that proves it: JSON
  encode/parse expects of values Rust just built, csrf/cookie-key expects
  behind require_user, double ASCII checks in pseudonyms, the login error
  merge, an `unreachable!` for flash types, the js_env order check (`env::base`
  always sets RAILS_ENVIRONMENT), and the horizon minutes parse (6 ASCII digits
  are checked just above it).
- **GraphQL**: `afterMessage` of a non-String type stays a Fallback ahead of
  `legacy_node_id`, as Rails coerces it.

## Gates

- **Gate 1** (`rust/scripts/sentinels-a/run.sh SET`, both servers, HTTP plus a full
  `public` schema row diff, admin/teacher/logged-out): accounts 102/108, accounts_misc
  94/111, courses 282/304, courses_writes 133/153, graphql 317/321, pages 19/24, batch4
  342/423 on the first pass. I fixed or reverted every DIFF my change caused, then
  re-ran each set against the cases that were not yet SAME. The remaining DIFFs also
  happen at HEAD, on branches I did not change:
  - cache headers and whitespace on authorized pages
  - the logged-out JSON 401 cache headers
  - the reports `?page=` empty 404
  - brand_configs
  - the remove_user updated_at
  - student_view
  - copy sequence offsets
  - unenroll/conclude `_method=delete` while logged out
  - subentries `rel ""`
  - CourseInstructors shortName
  - rubric 5 vs 5.0
- **Gate 2** (`rust/scripts/sentinels-a/gate2.sh`, check-suite ids, rust and external):
  43 spec files (25 API, 18 selenium), 2,326 examples per mode. External: 0 failures.
  Rust has 2 failures, and neither comes from this change:
  - `calendar_events_api_spec.rb:2796`: `uninitialized constant Icalendar` in the
    spec process, after the Rust ics feed answered 200. The feed (`calendar/feed.rs`)
    is untouched.
  - `discussion_topic_show_spec.rb:210` (group reply): a `debug_assert` panic in
    `policy/src/lib.rs:93`, "no Account rule names participate_as_student", reached
    from `ops_wave7::create_discussion_entry`. Neither file is in this diff.
- **Gate 4** (`mut.patch`: account notifications LOGIN_REQUIRED -> NOT_FOUND):
  73 of 76 identical on the mutant. The logged-out HTML POST create
  (302 to /login) is SAME on the real build and DIFF on the mutant. The 2 admin
  create DIFFs are the authorized-page cache headers that HEAD also has.

## Left, and why

- Re-reads of rows already loaded (only a race can miss them).
- Evidence that is a polymorphic belongs_to, a model validation, or config YAML.
  This includes horizon_course and the eportfolio content YAML.
- graphql `userSearchId`: `where(user_id: "abc")` is `IS NULL`, and user_id is nullable.
- copy_course adjust_dates: Rails raises after `course.save!`, so it is not before a write.
- reset_test_student unauthorized: gating it needs a masquerade session.
- assignments#show with a missing module_item: the 404 layout needs student_view_button.
- file_previews#show skips require_user, so the tag is wrong.
- The no-context `/assignments` login redirect has the unauthorized_to_login shape.
- update_discussion_types: `||` short-circuits and the values are not Arrays.
- The limit_user enrollment check: Rust excludes rejected enrollments, and Rails does not.
- The youtube flag 404 is an explicit render, not a raise.
- self_enrollments#new: the `@embeddable` 404.
- Route-local parse_id helpers: their callers mix find, where and api_find.
- The sections HTML unauthorized: the context of `/sections/:id` is not clear.
- dashboard_positions with non-scalar values: the auth order is per key.
- planner and ignore with an unknown asset_string: the classify casing differs.
- Generic grading 404 and routing helpers, roles that are not in the facts,
  brand_configs, the yaml family, and the raised sites not done.
  - custom_columns: the KeyError is really ParameterMissing.
  - Also history_api and period_writes.
- Reverted after gate 1 showed Rails answers differently:
  - accounts#settings 401
  - the usage INVALID_PAGE
  - the peer_review `_method` (Rails has a POST route)
  - late_policy POST create
  - courses#update html 401
  - the reports pagination total
  - graphql `relativeEntryId`

## Rebase

accounts, auth, files and graphql conflicted with commits that landed during the
gates (the shared csrf cookie helper, a non-Option `cookie_key`, `list_items`,
and `root_id_arg`). I moved my worktree to a61e19c47a6, kept the upstream version
of each conflicting site, and re-applied my remaining hunks by hand. Those were
the coercion-order moves in GetUserCourseStatistics and ReplyConversationQuery,
and the `discussion_node(raw_id, per_page)` signature, which keeps upstream's
`per_page == 0` check. Then I re-ran the gates:
- Gate 1: accounts 104/108, accounts_misc 97/111, graphql 319/321, batch4 621/687.
  No new DIFFs.
- Gate 2: 18 files.
  - 0 failures in external mode.
  - In rust mode, the same `:210` panic. `:108` (group name truncation width)
    failed once, then passed twice when run alone.

## Note for the coordinator

`canvas_test_11` is 91 GB. It holds the schemas `users_snap` and `dash_snap`, with
100M+ row tables that I did not create. A plain `pg_dump` of the DB (as
shared-errors' `diff.py` does) ran systemd-oomd into killing the session at 93.6G. My
`diff.py` dumps `--schema=public` only. I left those schemas alone.
