# Wave 15: audit (slot 9)

2026-11-30 21:45 UTC to 2026-12-01 01:50 UTC. Parity fixtures: `rust/scripts/audit/w15/run.sh <target>` (twin courses, Rails vs Rust, then a `verify.rb` DB compare).

## Commits
- `2687fee82e1` (check 2): `courses#users` logged the roster access and `assignments#show` the page view, then could still fall back (`users invalid page`, `complex override table`, `module overrides`, `page::render`), so Rails logged again (view_score 2.0, a roster row Rails never writes). Both log only once nothing can fall back. Files of courses (discussions-groups) and assignments-show.
- `423db8f0813` (check 3): RubricAssessment versions on assess, reassess and provisional publish, byte-identical to Rails. A reassess with comments always versions (`check_if_changes_are_worth_versioning` runs before `htmlify_rating_comments`). Shared: `assignment_versions.rs` decodes `rubric_assessments.data`.
- `35df7e72d5a` (check 3 + 2): AssignmentOverride versions on API create/update/batch/destroy and `learning_object_dates`; LOD on an assignment versions it like `update_api_assignment` (and sets `time_zone_edited`); a LOD page date change versions the WikiPage. `batch_update` checked its SLM fallback after writing; now before. `api_crud::write_update_versions` is `pub(super)`.
- `b9e5802c554` (coordinator lead): a REST graded topic create with HTML wrote the topic and assignment, then fell back on the nested assignment's description; `prerender_discussions` now prerenders nested assignments. Discussions-groups' file.
- `99a6c076b00` (coordinator lead): GraphQL `CreateDiscussionEntry` wrote the entry, then `submit_homework`'s guards could fall back. They run first now (`submit_homework_precheck`). Reproduced with any `Notification` row (`gql_entry`); the worker's one-off sighting is consistent with a leftover Notification, not proven. The month's audit partitions exist.

## Gates
- Gate 1, final on HEAD `a8d5159f86d`: ov_versions 6/6 (versions byte-identical), ra_versions 3/3 (byte-identical), lod_versions 9/9 (versions equal parsed; key order differs, YAML loads to a Hash), asset_log 2/2, topic_html and gql_entry STATE_OK (topic_html's only HTTP diff is the new assignment's id in two URLs).
- Gate 2 (rust mode, check-suite ids): assignment_overrides 89/0, provisional_grades_api 60/0, courses_api 427/0, discussion_topics_api 245/0, speedgrader_rubrics 22/0, speedgrader_rubric 7/0, peer_review_rubrics 11/0, moderate_submissions_with_graded_rubrics 1/0, assignments_show_assign_to 26/0, no_tray_assign_to 29/0, assignment_edit 44/0, the LOD assign_to specs 96/0 (wiki pages, quizzes, assignments index, discussions overrides), discussions_threaded 50/0, reply_attachment 9/0, group_submit 5/0, context_modules_progressions 21/0, discussion_topic_show 35/0. module_selective_release (2) and course_modules2_selective_release (2) failures fail Rails-only too; 2 more passed on rerun in both modes.
- Gate 3: overrides, rubric assessments, publish, courses#users and assignments#show were served by Rust; their only fallbacks carry reasons this work didn't touch.
- Gate 4: the cp14 binary fails every fixture (view_score 2.0 and a roster row; no rubric, override, page or assignment versions; two topics; two entries).

## Checked and fine
- Check 1 (nil params): the cp14 run included `2d8d7d1a46e`; its only Rust-only failures from it were the two provisional-grade status examples (`6bd6fdf65c9`). Rust 400s on a missing key mirror `params.require`, which treats nil as missing. The one non-path `params.fetch` (`grading_period_id`) is guarded by `.present?`. Seven suite examples that send nil form params were served by Rust and passed.
- Check 2: a scanner (`/scratch/wave15-leftovers/audit/tools/wtf*.py`) matched cp14's fired reasons against writes before them. Fine: categories assign, courses destroy and syllabus scan (fallback in another branch); `ensure_wiki_for_context`, `ensure_terms_of_service`, `find_or_create_role_category`, course claim and brand config `destroy_if_unused` (idempotent).
- Check 3: Course versions only on syllabus changes behind `syllabus_versioning`, which Rust handles.

## Left (archived in /scratch/wave15-leftovers/audit/)
- Latent log-then-fallback (never fired in cp14): collaborations/conferences index, courses api_show, syllabus, discussions index pages, quizzes index/show, modules index.
- Quiz versions are stub YAML across the quizzes area, and the LOD quiz path writes none. Real YAML needs `quiz_data` serialized.
- Unverified version gaps: peer review sub-assignments (`apply_peer_review_sync`), `duplicate_content`, live assessment outcome results.

## Cost
Rust +340/-63 in `crates/` over 5 commits, plus parity scripts. No new dependencies. Slowed by release builds of 15 to 25 minutes each.
