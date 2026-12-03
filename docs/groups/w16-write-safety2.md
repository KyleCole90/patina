# w16 write-safety2

Slot 6. 2026-12-03. Log: /scratch/wave16-leftovers/write-safety2/LOG.md.

## What changed
- `cb3220682f6` shared: a 500 after a write now does what Rails does.
  - Measured first (force.sql, a failing `delayed_jobs` insert on entry
    create). Rails keeps every row written before the error: the action isn't
    one transaction. It then writes an `ErrorReport` and returns its id as
    `error_report_id`. Rust needs no new transaction.
  - `after_write.rs`: a task-local notes the user, the root account, the
    session id and the first error. `proxy::forward_parts` writes the report
    with Rails' exception class, the PG message plus its cause, the
    `config/teams` team and the meta headers.
  - Route lookups (meta `o=`/`n=`, `path_parameters`) fall back from
    `docs/route-actions.tsv` to the full `oracle/route-coverage.tsv`. Group
    entry routes were missing from the first table.
- `5cbe3443b8a` (108 files): `check.py` now follows calls into functions in
  the same crate, one level deep.
  - Each function gets a summary: does it write, can it fall back.
  - It skips `return` calls, match arms and tail calls.
  - A call whose statement already maps to `after_write` or `AFTER_WRITE`
    counts as answered.
  - `--direct` keeps the old behavior, and `WS_ALL=1` lists answered calls
    too.
  - Its findings are fixed the same way as in write-safety: 217
    `after_write` mappings and 60 `// write-safety:` annotations.
  - Checks moved ahead of the first write:
    - assignment destroy: rubric and mastery paths;
    - GraphQL createDiscussionTopic: group category and overrides;
    - inbox `add_message`: forwarded messages;
    - enrollment invitation: the referer and the flash shape.
  - Conditional maps apply where the earlier write happens on only some
    branches:
    - assignment destroy (`checkpoints`);
    - announcement lock pref (`graded`);
    - group invite (`wrote`);
    - collaboration update;
    - web comment file (`provisional`).
  - Runs: 0 with `--direct` and 0 with the full check, on the rust-port tip.
- `2440f571e76`: entry create enqueues the materialized-view job after the
  entry's participants, stream items and user touches. Rails does this in
  `after_transaction_commit`. With the old order, a failing enqueue kept
  fewer rows than Rails.
- `2462264e7e2` job 3: files#index now serves users who belong to groups.
  - It reads groups with Rails' `current_groups` SQL. A course group shows
    only for the current course.
  - Each group gets file rights, usage rights and its root folder.
  - fuc-tail3 gains `FORCE_UNDO` and an s2 case.

## Gates
- Gate 1, slot 6, both servers:
  - forced `ws_entries`: 17 of 20 identical, `error_reports` included. The 3
    that differ are proxied `add_reply` course cases (threaded-topic fallback,
    no prior write), where the only difference is the proxy's
    `X-Forwarded-For` in the report data.
  - `ws_entries`: 20 of 20.
  - `ws_files_pages` with s2 in a course group and an account group: 12 of 12;
    s2 is served by Rust. The logged-out and unauthorized cases are included.
- Gate 2, both modes, 14 spec files, all OK:
  - API: discussion_topics_api 245, conversations_api 117, groups_api 117,
    submissions_api 403, submission_comments_api 23, assignment_overrides 89,
    peer_reviews_api 58.
  - Selenium: new_files 39, files_v2/files 54, files_toggle 6, courses 11,
    speedgrader_teacher_submission 22, gradebook_grade_edit 44,
    discussions_new_page 59.
  - Two failures were on the external side only.
- Gate 4 (own target dir `/scratch/cargo/write-safety-g4`): with the enqueue
  moved back, forced `ws_entries` drops to 10 of 20. Participants, stream
  items and user touches are missing.

## Left, and why
- The 108-file fix commit got gate 2 on a subset only. Its spec selection
  covers the routes whose success path changed (API specs for every touched
  write route the traffic shows, plus files, enrollment invitation, gradebook,
  speedgrader and discussion create pages). GraphQL alone reaches 220 spec
  files. Most `after_write` mappings change only the error path, which no
  check-suite spec exercises.
- Rails' `@entry.save` transaction isn't mirrored. A DB error inside it
  rolls back in Rails but keeps the rows in Rust.
- `From<canvas_db::Error> for Fallback` ("database error") still proxies.
  The checker treats that as a fallback only where a `?` follows a write.
- `inst.team` is the owner of the controller file, an approximation of
  `CodeOwnership.for_backtrace`. A JSON body's `request_parameters` is
  recorded as `{}`.
- Users with more than one enrollment row (s1, teachers) still fall back on
  files#index (`user enrollments order`). Rails joins without an ORDER BY.
- Some lines I added are wrapped at rustfmt's 100 columns. An accidental
  `cargo fmt` was undone file by file (tools/resolve.py), and the counts
  were checked against a backup.
- No gate 4 run for the files port. Reverting it turns s2 back into a
  same-as-Rails proxy.
