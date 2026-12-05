# w17 write-safety3

Slot 1. 2026-12-04. Log: /scratch/wave17-leftovers/write-safety3/LOG.md.

## Counts
- `check.py` (the new one) on the w17 base: 4,949 fallbacks after a
  write at 933 sites. The w16 checker reported 0 on the same tree.
- Now: 0, and 0 with `--direct`, also on the tip after the last landing
  (`a3c02a2d4a8`).
- `Fallback(` in the 141 touched files: 3,461 before, 3,471 after. The
  count rises because `Fallback::after_write(Fallback("why"))` keeps the
  reason. 284 `after_write` mappings and 111 `// write-safety:`
  annotations were added.

## What changed
- `d84f7cb183d` page shell: the modules page bug.
  - `CourseShell` saved `content_participation_counts` (the badge) while
    loading. A page that fell back afterwards had Rails save them again.
    The shell now only computes a `BadgeWrite`; `layout::render` applies
    it once Rust renders the page (not for bare, borderless LTI or mobile
    embed layouts, which Rails doesn't count).
  - The layout's own fallback reasons (assets, root flags, mobile UA,
    deferred bundles, fonts, timezone js, head assets, top nav tools,
    theme preview, brand account) run in `layout::preflight*` when the
    shell loads, before any write.
- `12e78e461e0` asset access: `AssetUserAccess` writes go into a
  task-local queue (`asset_access::after_answer`), which `page_view`
  runs only when the response wasn't proxied. 12 db log functions now
  use it.
- `fff56316689` db: lazy find-or-create, touches and recounts that
  Rails' rerun finds done are marked. `check_quiz_sync` checks the quiz
  version YAML before the grade's first write.
- `5bc1a45bfcb` web: errors after a write answer `Fallback::after_write`.
  Checks that need no write moved ahead of the first one:
  - error pages: session key before the error report;
  - `rescue.rs`: the request format before `log_exception`;
  - assignments#index: the grading standard check.
  - `with_module_actions_env` maps module-action errors to after_write.
  - AGS scores (`submitted`) and the web comment (`provisional`) map
    only on the branch that wrote.
- `6fc7ca2fcab` `check.py` follows calls through both crates, to any
  depth. It reads db functions too. Additions:
  - fn-level `// write-safety:` (idempotent for every caller);
  - `// write-safety-answered:` (every caller maps the fn's fallback,
    checked at each call);
  - `if let Some(res) = f().await { return res; }` dispatch chains;
  - converters returning `Fallback` and `map_err(fn)` references;
  - a `GradeError` has no `From` into `Fallback`, so a web caller's
    conversion line is what gets checked;
  - a callee falls only through `?`, a return, the tail or a `match`
    (`let _ =` and `if let Ok(..)` drop it).
  Proof: with HEAD's shell, layout, context and asset-access files put
  back, the new checker flags modules `index_page` (write at 806,
  fallbacks at 810, 811, 813, 827; 1,078 flags in all), and the w16
  checker reports 0 on the same tree.

## Gates
- Gate 1, slot 1, `rust/scripts/write-safety/ws3_diff.py` (every row a
  request inserts or updates, all tables): 7 of 8 identical.
  - Modules served, modules proxied after the shell (conditional
    release), course home, the quiz API proxied after its access log,
    logged out (302), and unauthorized modules and course home (401).
  - Topic show differs by one row: Rust's `files_store` touch of the
    user when it creates the unfiled folder. Rails' `touch_context`
    runs in `after_transaction_commit` and left no row on the test
    server; why is open. This branch didn't change that code.
- Gate 2, slot 1, external vs rust, 14 files: no rust-only failures.
  - API: submissions_api 421, discussion_topics_api 248,
    context_module_items_api 130, context_modules_api 101,
    quiz_submissions_api 48, quizzes_api 114, error_handling 1.
  - Selenium (release build): context_modules_student 94,
    context_modules 50, assignments 122, discussion_topic_show 41,
    gradebook 54, gradebook_grade_edit 44, courses 11.
  - `submissions_api_spec.rb:303` (submitted_since) failed once under
    rust; alone it passes in both modes.
  - These ran before the last rebase; gate 1 was rerun after it.
- Gate 4, own target dir: with the access log run even when proxied,
  the quiz API case differs (Rails' row plus Rust's). Writing the badge
  count before the fallback does not show in rows: Rails' rerun upserts
  the same count, so the badge part of the original bug only cost a
  second write, not wrong data.

## Left, and why
- A DB error after a write still proxies (`Fallback("database error")`,
  `db_err`'s "db error"). The checker leaves this class out; it is every
  `?` on a query.
- `VersionError::Unsupported` after a write: 47 flags when the checker
  counts it (`version-error-flags.txt` in the log dir). Most become
  `sqlx::Error::Protocol` inside the db crate.
- Local closures returning a `Fallback` aren't followed (AGS scores'
  `grade_err` was fixed by hand).
- `run_graded_topic_create` deletes the assignment its bare create
  wrote, then proxies. The delete covers the assignment's rows, not
  every side effect of the create.
- Gate 2 covers routes whose success path changed. Most `after_write`
  mappings change only an error path that no check-suite spec reaches.
