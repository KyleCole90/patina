# Wave 28 dates and YAML

Slot 6. Evidence is in `/scratch/wave28/gaps-dates-yaml`. Touched `Fallback(` sites stayed at 0. Write safety found 0.

- d323c77ce84 and a369191158f share calendar zone rules and preserve typed times, aliases, binary and complex YAML keys.
  Scans of 1,451 and 1,453 text columns yielded 140 documents from 14 populated columns. All matched Psych dumps or errors.
  Ten tests passed including the 429-case corpus. HTTP and DB matched 22/22. Empty columns and cyclic data remain unverified.
- 9b97c09e5fe preserves quiz submission deadlines, answer visibility, moderation and planner notes. Six tests and 18/18 HTTP and DB cases passed.
  Dropping the extended lock lost 294275-12-31 23:59:59.123456 in JSON and SQL. Rust passed 364 examples in 22 files with 1,928 requests and 0 proxies.
  Rails failed student_planner_spec.rb:136 once. Both passed 45/45 on retry and 109/109 on the quizzes API rerun.
- 8c442e56418 and d1335f1c217 share wide civil dates across SQL, policy and job scheduling. No new external crate.
  b8f177a392e covers live assessments, f3887141400 grading periods, a243ba03aab account notifications and 7ab3b48b81f courses and SIS.
  495213499a4 covers files, modules, pages and quiz unlock_at. b08d5a24f57 covers calendar events, conferences and delayed jobs.
  b708833ec26 covers assignments, discussions, checkpoints, LTI and cached student due dates. Narrow ar_cast sites fell from 34 in 23 files to 0.
- Continuation HTTP and DB matched 128/128 on Rust across attributes (10), writes (36), quiz unlock (6), calendar (28), LTI (20) and assignments (28).
  Dropping extended notification dates changed 200 to 400 and lost rows. The clean build matched. Coverage is scoped to these attribute paths.
  Both modes passed 2,249 examples from 21 files. After merges we reran overlapping specs including calendar, discussions, assignments and quizzes.
  The last nine files passed 981/981 with 1,177 Rust requests and 0 proxies. We rechecked the merged job consumers and repeated assignment and LTI parity.

| UTC, December | Rust lines added / removed | Ruby groups sampled (whole group lines) | Main delays |
| --- | --- | --- | --- |
| 16 13:36–19:03 | 1,011 / 1,005 including zone move | Quizzes (16,209), dashboard (3,781) | Build queue, commit guard |
| 16 19:23–17 03:38 | 1,478 / 1,421 | Assignments (22,827), calendar (6,755), courses (14,775), LTI (14,106) | Rebuilds, shared job changes |
