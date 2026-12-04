# w17 graphql-d

GraphQL one-off resolver fallbacks, everything except discussions. Slot 11.

## What changed

Commits, in landing order:

1. `735c85eee6b` gradebook: share restrict_quantitative_data
2. `f68f29dd767` graphql: root field error and missing module helpers
3. `aa18920b7bd` graphql: port one-off resolver fallbacks
4. `f79728f4a4c` graphql: fix the introspection root fields test

`Fallback(` in `routes/graphql/` and `graphql.rs`: 1097 at the base
(`1749c3fef0a`), 991 after. "unrecognized query document": 57 to 0.

- **Notification preferences** (`ops_w16_notif.rs`). Missing variables
  answer graphql-ruby's required-variable error. A missing account id, or
  an incomplete channel/category/frequency trio, answers the validation
  error payload. A missing account, another user's channel or an empty
  category answers `not found`. Every mutation runs in
  `PostgresTimeoutFieldExtension`, which is a transaction, so an
  ExecutionError raised after a write rolls the write back. Rust answers
  `not found` before writing anything.
- **Unreadable prefs YAML** (`ops_wave6`, `ops_dashboard`, `ops_wave7`).
  The five local decoders now call the shared
  `dashboard::decode_prefs_hash` (`raised::yaml`). YAML Psych rejects
  still goes to Rails before any write.
- **site_admin lookup** (`graphql.rs` flag env, `ops_reads`). These use
  `site_admin::id` in test mode, where the row may not exist yet.
- **Grading standard data** (`ops_reads`, `db/graphql_reads`). This models
  `GradingStandard#data`: `version` is `super || 1`, and version 1 is
  upgraded (each value becomes the next value plus 0.01, the last becomes
  0, then `round(4)`). Hash data enumerates as pairs. HEAD ignored the
  version and served version 1 and nil-version standards unupgraded. An
  unknown version, or nil arithmetic, raises in Rails, so Rust falls back
  before any write.
- **GetModuleItemsQuery** (`ops_modules`, `ops_extra`, `ops_batch2`).
  Deleted content answers `content: null`. A missing module answers
  Rails' 500 (`NoMethodError` "undefined method 'association' for nil")
  through `after_write::RubyError`, via `helpers::missing_module`.
- **SharedCourseRubric**. Account rubric contexts join the permission
  scope. `hidePoints` uses the gradebook's `restrict_quantitative_data`
  when the association is an Assignment. A rubric of another course still
  goes to Rails.
- **SetOverrideScore, PostAssignmentGrades, CreateAllocationRule**. These
  answer `not found` and the moderation error, using
  `helpers::root_field_error` with the real field location.
  SetOverrideScore's enrollment id takes `relay_or_legacy_id_prepare_func`'s
  shapes.
- **Executor** (`exec.rs`). The 57 "unrecognized query document" sites
  now return `None`, so the request falls through to the projection
  executor. This also unblocks ops_extra's GetModuleItemsQuery document,
  which ops_modules shadowed. `__typename` on an abstract field resolves
  from a witness key when one object type's fragment has a key only it
  has; otherwise the plan misses as before. `__type` and `__schema` root
  fields map to their introspection types.
- **Missing variables**. 22 `missing <var>` fallbacks in `ops_reads`,
  `ops_inbox_outcomes` and `ops_people` answer `required_variable`.

## Gates

- **Gate 1** (`rust/scripts/graphql/w17d/run.sh <case>`, slot 11, release
  binary). Every response was identical. DB rows matched after each case.
  The cases cover unauthorized and logged-out requests.

  | Case | Identical | Served by Rust |
  |---|---|---|
  | notif | 13/13 | 13 |
  | so | 10/10 | 10 |
  | pa | 5/5 | 5 |
  | misc (prefs YAML, 11 grading standard shapes) | 40/40 | 25 |
  | modules | 23/23 | 15 |
  | proj (abstract `__typename`, `__type`) | 32/32 | 32 |

  The executor's own gate 1 (`exec/gate1.sh`) gave 1648/1648 identical,
  with 1372 served by Rust. The remaining proxied responses go to Rails for
  reasons outside this group: GetAssignments admin viewer, module visibility
  for non-admins, and file or LTI student module items.
- **Gate 2** (both modes, release binary, 18 files). This set is every
  check-suite file that reaches the touched resolvers, plus
  discussions_edit_page, which reruns graphql-exec's skipped gate 2.
  Each mode ran 582 examples. Rails failed 2 and Rust failed 2.
  - course_modules2_teacher:78 fails in both modes.
  - profile_communications fails one example with Rails alone. It
    passes on Rust.
  - srgb_grading:472 failed once on Rust, then passed 30/30 in three
    reruns. It reads the DB right after clicking Submit, before the
    second REST submission PUT lands. That PUT is outside GraphQL.
- **Gate 4** (own target dir). Making version 1 skip the upgrade (HEAD's
  bug) drops misc to 36/40.
- **Write safety**. `check.py` reports 0 fallbacks after a write.
- `table_tests` and the `exec::` unit tests pass (11, 1 ignored). The
  first run caught a wrong test in `aa18920b7bd`; the fix is `f79728f4a4c`.

## What is left, and why

- **Notification preferences**: another user's preferences, localized
  category names, and `titleize` of custom categories. Each needs the
  notify_store locale work (notify-b).
- **GetStudentAssignment**: the content and null cases depend on
  submission state Rust doesn't load yet.
- **Outcomes**: global outcome contexts (SearchOutcomeAlignments, course
  alignment stats) need the global outcome group walk.
- **Time zones**: these sites belong to the timeparse-b family.
- **ViewableSubmissions filters** and **SetOverrideScore** for
  non-student enrollments stay with Rails.
- **"Assignment not found"** needs i18n before Rust can answer it.
- **GetDiscussionsQuery** (graphql-c's area) asks the Course policy for
  `manage_forum`, which no Course rule names. Debug builds trip the
  `debug_assert` in `Policy::grants`. Release builds answer false, the same
  as Ruby. Run the executor's gate 1 on a release binary.
- Debug builds need `RUST_MIN_STACK=16777216` for UpdateUserDiscussions
  mutations, which is the known debug-only stack overflow.

## Cost

- Wall clock: 2026-12-04 12:57Z to 20:55Z.
- Rust lines: 17 files, +442/-284. Gate scripts: 467 lines.
- Slowed by: cargo slot waits (about 80 minutes for the first build, which
  then took about 35 minutes under load), a debug build stack overflow,
  and /tmp running out of inodes, which lost one gate 2 run.
