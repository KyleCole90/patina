# Wave 6: grading-lti (slot 13)

The Gemini run hit a quota error about 3.5h in and committed nothing. Opus (medium) took over from its leftovers at 08:57 UTC, stopped porting at 11:00 and finished gates at 13:40.

## Leftovers
- Kept, verified and committed: grade_summary, sections and terms HTML, enrollments includes, legacy rubrics.
- Discarded, with copies in `/scratch/wave6-cancelled/grading-lti/`:
  - LTI launches: they need an unported `Page.borderless_lti`.
  - LTI context-control filtering: it hides tools that have no control rows, which is unverified.
  - originality versions.
  - grading_config BigDecimal YAML: the Psych format was guessed.
  - unwired `grading_rubrics.rs`.

## Requests moved (Gate 3: cp5 before → rust log after)
| target | before | after |
|---|---|---|
| grade_summary grading periods | 58 | 0 |
| grade_summary multiple observed students | 14 | 0 |
| sections#show HTML | 36 | 0 |
| legacy rubrics#index/#show HTML | 32 | 3 (`outcome long_description sanitize`) |
| terms_api#index HTML | 12 | 0 |
| enrollments observed_users / group_ids | 15 | 0 |
| outcome_rollups contributing_score | 2 | 0 |

## Gates
1. HTTP parity on a HEAD build plus the fix:
   - gradebook: 79 of 79. ENV.students is sorted in the diff because Rails builds it without ORDER BY.
   - enrollments: 612 of 612.
   - outcomes-rubrics: 266 of 266.
   - All three send refusal requests from an outsider, a student and a sub-admin.
2. Check-suite ids, 20 files, 594 examples: external 594 of 594 pass and rust 594 of 594 pass. No failures are shared between the two modes.
3. On the gate 2 runs, Rust served 1,599 of 1,695 requests in batch 2 and 85 of 99 `/courses/:id/grades` requests. The top remaining fallbacks in my area are `grade_summary rubrics or originality` (14) and `crosslist with enrollments` (5).
4. Negative control: with the `section` JS bundle dropped from sections#show, course_sections_spec fails 12 of 19 examples. Reverted.

`table_tests` passes on HEAD.

## Commits
- `0aaad641be5` grade_summary
- `91af0cf9514` enrollments
- `1475deec722` rubrics
- `07bc59a4366` fixes the rubric import/export flag in `gradebook/pages.rs`. This bug existed before this wave.

No shared-code changes and no new dependencies.

## Still in fallback
LTI `non-application display_type` (23), `Account.default creation` (23), `/api/lti/tool_settings` (17), update_submission (38), log_api_asset_access (39), rubrics POST (17), grading_rubrics (12). Reason: time box. The loaded machine made each release build take about 25 minutes.
