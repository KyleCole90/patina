# w16 graphql-b

Slot 2. 2026-12-03 ~12:10 to ~14:40 UTC. Owns every `routes/graphql` file except
graphql-a's six (ops_grading, ops_inbox_outcomes, ops_reads, ops_wave10,
ops_batch2, ops_extra). Log: `/scratch/wave16-leftovers/graphql-b/LOG.md`.

## Count
`Fallback(` in my files (plus `graphql.rs`): **1067 before (`4fa1b21d321`), 607 after**.

## What changed
- `12b5821b971` (shared, two new files, plus `mod` lines in `graphql.rs`):
  - `raised::db_err`: if Postgres raises, Rails raises on the same statement too,
    because `GraphQLController` rescues nothing. If the connection fails, Rails'
    statement fails the same way. In both cases Rust now answers the 500 and writes
    the `ErrorReport` itself (`Fallback::after_write`). A flag `Unported` keeps its
    own reason. Rust-only errors, such as a row Rust can't decode, still go to Rails.
  - `variables::required_variable`: graphql-ruby's 200 `Variable $x of type T! was
    provided invalid value` for an absent or null required variable, with the
    1-based position of its `$`. Unit tests are checked against Rails' output.
- `8e6a1e373c3`: the call sites.
  - 409 db, policy-load, policy-eval and flag-eval sites now use `db_err`. Six
    local `db_err` copies are gone.
  - 51 missing-variable guards now use `required_variable`.
  - Gate scripts are in `rust/scripts/graphql/w16b/`.
  - graphql-a added its own `db_err` to its files in `2c8d158caf3`. The two are
    duplicates that could merge later.

## Gates
- Gate 1 (`w16b/gate1.sh`):
  - Missing variables: 24/24 identical. GetCourseName, CommentBankItemsCount and
    LtiAssetProcessors, each absent and null, for teacher, student, outsider and
    logged out. Rust served 26 of 28.
  - Forced Postgres error (the `comment_bank_items` table renamed, then Rails
    restarted so its prepared statements drop the old table): 4/4 identical
    bodies, with `error_report_id` masked.
  - Both servers wrote an ErrorReport row with the same user, account, category
    and method.
  - The ErrorReport message differs: Rails fails first on its column-metadata query
    (`attrelid = 'public.comment_bank_items'::regclass`), while Rust fails on the
    COUNT itself.
  - The 2 proxied requests in the forced run were already proxied before this
    change (`commentBankItemsCount other user shared courses`).
- Gate 2, check-suite ids in external and rust modes, 0 failures in both:
  modules items teacher 43, modules student 43, discussions_new_page 59,
  srgb_grading 30, speedgrader_discussion_submissions 37, comment_library 4.
- Gate 4: a build in its own target dir with the variable location's column off
  by one made the logged-in variable cases differ. The committed build gives 24/24.

## Left, and why
- 607 sites remain. About 380 of them use a reason that appears only once. Each
  is a separate gap in one resolver: YAML preferences, validation errors, time
  zones, html sanitize, mention parsing, and similar. They need porting one
  feature at a time, which this run didn't reach.
- 15 sites say `unrecognized query document`. A document Rust doesn't know needs
  a general GraphQL executor, so these stay.
- Two shared fallbacks stay inside the helpers: a decode error, and a variable
  value of the wrong type. For a wrong-type value, Rails prints a coercion message
  that the port doesn't write.
- Writes: `db_err` called after a write still proxies on a decode error, as the
  local copies did before. The write-safety checker can't follow `db_err` because
  more than one function has that name.
