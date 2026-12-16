# Wave 28 dates and YAML

Slot 6. Literal `Fallback(` sites on touched paths stayed at 0. Write safety found 0.
Evidence and scripts live in `/scratch/wave28/gaps-dates-yaml`.

- d323c77ce84 and a369191158f share the calendar timezone rules with core,
  reconstruct partial typed times and preserve Ruby aliases, binary and complex keys.
  Two seed states scanned 1,451 and 1,453 text columns. All 140 corpus entries
  from 14 populated columns matched Psych dumps or exception classes. Ten tests
  passed including the 429-case corpus without skipping aliases. YAML HTTP and DB
  comparisons matched 22/22. Empty columns and cyclic data remain unverified.
- 9b97c09e5fe keeps wide quiz submission deadlines, answer visibility,
  moderation cutoffs and planner note dates through SQL, versions and responses.
  Six focused tests passed. All 18 HTTP and DB cases matched on Rust. Dropping
  the extended lock in gate 4 lost 294275-12-31 23:59:59.123456 in JSON and SQL.
- Gate 2 ran 364 examples from 22 files per mode. Rust passed all with 1,928
  requests and 0 proxies. Rails failed student_planner_spec.rb:136 once.
  Both passed 45/45 on retry and 109/109 on the final quizzes API rerun
  (138 Rust requests, 0 proxies). The commit guard built the merged grading edits.
- Remaining risk includes quiz unlock_at and 34 narrow ar_cast calls in 23 files
  (remaining.txt). Those SQL row types and consumers still require NaiveDateTime
  and lose years outside chrono. The wide parser alone cannot preserve them.

| UTC on Dec 16 | Rust lines added / removed | Ruby scope | Main delays |
| --- | --- | --- | --- |
| 13:36–19:03 | 1,011 / 1,005 including zone move | Parts of quizzes (16,209) and dashboard (3,781) | Build queue, commit guard |
