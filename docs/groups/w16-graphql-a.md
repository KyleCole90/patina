# w16 graphql-a

Slot 1. 2026-12-03 12:10 to 15:40 UTC. Owns ops_grading, ops_inbox_outcomes,
ops_reads, ops_wave10, ops_batch2, ops_extra. Log: /scratch/wave16-leftovers/graphql-a/LOG.md.

`Fallback(` sites in the six files: **1016 before, 525 after**.

## What changed
- `4b4f0a813c7` shared: `Fallback::raised`/`flags` (api/mod.rs). Removed again in `8ac5ecf016a` once graphql-b's `raised::db_err` (`12b5821b971`) landed: it does the same but still proxies a decode error only Rust hits.
- `2c8d158caf3` db error, policy/coursework load error, policy/flag eval error (~430 sites and the local `db_err` helpers): Postgres or the connection raising now gets Rails' 500 and ErrorReport from Rust, since Rails' `GraphQLController` raises on the same statement. Flag `Unported` stays a named fallback.
- `8ac5ecf016a` the switch to `raised::db_err`, and 44 "missing X variable" sites now use `variables::required_variable` (graphql-ruby's 200 variable error). A wrong-typed value still goes to Rails.

## Gates
- Gate 1 (`rust/scripts/graphql/w16/raised.sh`, `vars.sh`, slot 1):
  - GetProgressOverview: student, teacher, unauthorized outsider, logged out: 4/4 identical. With `submissions` renamed away: 4/4 identical, and the two 500s are served by Rust. Each side writes one ErrorReport. Rust's says `PG::Error` and Rails' says `PG::UndefinedTable` (rule 5: class).
  - Required variables: 18/18 identical over 9 ops (no variables, plus a wrong type), 8 served by Rust. The wrong-type cases go to Rails as designed. `GetModuleItemsQuery` goes to Rails because ops_modules (graphql-b) dispatches it first.
- Gate 2 (external and rust, check-suite ids), a sample of 10 of the 203 files that hit my ops: srgb, gradebook learning_mastery and controls, discussions new and edit page, conversations message_sending, peer_review_rubrics, outcome, peer_review_widget, dashboard_observer. External 283/283, Rust 282/283. `dashboard_observer[1:6:5]` passed 2/2 reruns, so it is flaky. After the second commit, 5 files rerun in Rust mode: 114/114.
- Gate 3: on slot 1, 1,437 graphql requests were served by Rust and 1 was proxied (my user-prefs probe, below).
- Gate 4: a build in its own target dir (`/scratch/cargo/graphql-a-neg`) with `raised` returning a named fallback. Both forced 500s went back to Rails (served_by_rust=False), and Rails wrote all 4 reports.

## Left, and why
- 26 `unrecognized query document`: these need a general GraphQL executor. They are real blockers.
- About 400 one-off reasons (invalid ids, YAML shapes, ViewableSubmissions, mutation edge cases). Each is its own port, and I ran out of session before starting them.
- Shared code, not mine: renaming `user_preference_values` fails in Rust's context build before the handler runs, and that is proxied as "database error". `after_write::classes` has no `42P01` → `PG::UndefinedTable`.
- Gate 2 covered 10 of the 203 spec files. The change only touches error paths.
