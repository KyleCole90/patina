# Wave 5: gradebook (slot 8)

Gemini 4 Neon started this worker. A quota error stopped it about 2h20m in, before it committed anything. Opus took over at 22:00 UTC and finished at 01:03 UTC (2026-11-24/25). The Gemini changes left in the working tree compiled on HEAD, and every touched spec passed in both modes. Opus verified and committed them as they were. Opus ported nothing new in the time left.

## Commits
- `9dc15923678` serializers: score_to_grade with grading standards. This is the shared-code commit. It is backwards-compatible: `Rows` gets a `grading_standards` map, `View` gets standard helpers, and `course_json`/`enrollment_json` call them. It also reads `allow_final_grade_override` as the string "true", as Rails does. 4 files, +400/-38.
- `67ccf2d16dc` gradebook: grade summary (`/grades`, `/grades/:id`), gradebook_uploads create and show, the learning-mastery and enhanced individual gradebook pages, and POST `_method` overrides for settings, columns, column data, filters, late policy and grading periods. 10 files, +4077/-103.

## Requests moved (Gate 3 on my 9 spec files, cp4 → now)
- `score_to_grade with a grading standard`: 192 → 0
- `gradebooks#show learning_mastery view`: 62 → 0
- `gradebooks#show enhanced individual gradebook`: 24 → 0
- `gradebooks#grade_summary student HTML view`: 33 → 0
- Unregistered `gradebook_settings` POST, `grades/:id` and `gradebook_uploads` POST: 70 proxied at cp4 → now registered.
- Gradebook routes during Gate 2: 1061 served by Rust, 86 proxied.

## Gates (HEAD `c9e4359e192` plus my commits, slot 8)
1. HTTP parity (`rust/scripts/gradebook/run.sh`): 72 of 72 identical, including the student 403/401 refusal cases.
2. Check suite: 501/501 in rust mode. The files are enrollments_api, student_grades_page, grades, weights_on_student_grades_page, gradebook_uploads, srgb, outcome_gradebook, gradebook and gradebook_a11y. The same files passed in external mode before the commits.
3. See "Requests moved" above.
4. Negative control: I made `course_score_to_grade` return "BROKEN". 5 enrollments_api examples failed (override and current_grade cases). I reverted it.

`table_tests`: pass.

## Still a fallback in Rails
- `grades/:id`: 39 proxied in Gate 2. The reasons are rubrics or originality, and grading periods (14 each). These parts of the page are not modeled yet.
- `gradebook/update_submission` (39 at cp4): not ported, not enough time.
- `gradebook_csvs#create`: needs GradebookExporter. Also `submissions_upload`.
- Unauthorized HTML requests on these pages still go to Rails on purpose.
