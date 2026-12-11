# Wave 21: assignments (slot 6)

Area: `rust/crates/web/src/routes/assignments.rs` and
`rust/crates/web/src/routes/assignments/` (plus DB helpers in
`rust/crates/db/src/assignments_store.rs` and shared score-row
ordering in `rust/crates/db/src/grade_calculator.rs`).

## Summary Counts

| Metric | Before (`be5a2440620`) | After | Delta |
|---|---:|---:|---:|
| Unregistered routes (`route-coverage.tsv`) | 0 | 0 | 0 |
| `cp20-rust` proxied hits in area | 0 | 0 | 0 |
| `cp20-proxied` hits in area | 4 | 0 | -4 |
| `Fallback(` in `routes/assignments*` | 549 | 196 | -353 (-64.3%) |

`cp20-proxied` hits closed (`4 -> 0`, all in `ea5bca23c28`):
- `assignments#show a2 observer` (2 hits on `GET /courses/:id/assignments/:id`, `spec/integration/assignments_spec.rb[4:3:2:1]`): ported A2 observer view rendering in `pages.rs`.
- `assignments#show anonymous` / `grading_schemes` (2 hits): ported anonymous show view, grading scheme rendering, and `5cda954090c` group-graded download button (`assignment_group_representative_ids`).

## Changed

Commits landed on `rust-port`:

1. **`ea5bca23c28`** — `assignments: A2 observer, anon show, grading schemes`
   - Closed all 4 `cp20-proxied` hits and ported `5cda954090c` group-graded download button (`549 -> 534` `Fallback(` sites).
   - Gate 1: `b1` 32/32 + `w20` `show`/`syllabus`/`periods` 94/94; Gate 2: 5 specs 0 regressions; Gate 4: `mut_b1` 7/32 flipped.
2. **`5e67713e31b`** — `assignments: port LOD, peer reviews, secure_params, groups`
   - Ported LOD updates (wiki pages, discussion topics, quizzes), all 36 `peer_review_crud` sites, `secure_params` HS256 JWTs, and groups/API edge cases (`534 -> 419` `Fallback(` sites).
   - Gate 1: `g2` (`b2_lod`, `b2_pr`, `b2_groups`, `b2_misc`) + `w20` suites; Gate 2: 8 specs 0 regressions; Gate 4: `mut_b2` flipped.
3. **Combined final commit (`assignments: port remaining in-area fallbacks (B3-B6)`) — Batch 3 slice**
   - Ported `relock.rs` (`4 -> 0`), `group_web.rs` (`3 -> 0`), `groups_api.rs` (`3 -> 0`), `assignments.rs` (`12 -> 3`), `web_actions.rs` (`21 -> 3`), `overrides.rs` (`42 -> 15`), plus Wave 21 DB helpers in `assignments_store.rs` and fixed `rust/scripts/w21-assignments/cases.py` (`419 -> 355` `Fallback(` sites).
   - Gate 1: `b3_index` 15/15 `[rust]`, `b3_freezer` 3/3 `[rust]`, `b3_overrides` 12/12 `[rust]`, `b3_web` 11/11 status+body `[rust]` (7/11 rows identical, 4 pre-existing sequence/lock_version diffs), `w20 ovr` 3/3 `[rust]`, `w20 groups` 9/11 `[rust]`; Gate 2: 13 specs (243 examples, 0 failures, incl. `assignment_edit_spec` 44/0, `assignments_grading_type_spec` 13/0, `assignments_index_assign_to_spec` 20/0, `assignments_index_peer_review_spec` 9/0, `assignments_peer_review_override_dates_spec` 10/0, `assignments_peer_reviews_spec` 30/0, `assignments_rubrics_spec` 33/0); Gate 4: `mut_b3` caught `bucket past stu` (`14/15`).
4. **Combined final commit (`assignments: port remaining in-area fallbacks (B3-B6)`) — Batch 4+5 slice**
   - Combined Batches 4 and 5 across `api_crud.rs`, `submittable.rs`, `moderation.rs`, `duplicate.rs`, `resource_links.rs`, `grading_periods.rs`, `checkpoints.rs`, `checkpoint_dates.rs`, `date_details.rs`, and `overrides.rs` (`355 -> 250` `Fallback(` sites).
   - Ported SIS/`ab_guid`/`freeze_on_copy`/LDB/moderation/unpublish params and validation errors in `api_crud`, `differentiated_files` (`Attachment`) GET/PUT + override versions + graded due-date recomputation + override `Array` validation errors in `learning_object_dates`, and checkpoint override student/set updates + `Checkpoints::*Error` handling.
   - Gate 1: `w20 valid` 30/30 `[rust]`, `b4_destroy` 3/3 `[rust]`, `b4_params` 15/16 identical `[rust]` (16th differs only on PG `jsonb` key order inside `versions.yaml`), `b4_submittable` 2/2 status+body+model rows `[rust]`, `b5_checkpoints` 9/11 identical `[rust]` (11/11 status+body+model rows; only 2 row diffs: `scheduled_smart_alerts` serial ID 3,4 vs 1,2 and Rails `Attachment#infer_encoding` delayed job), `w20 lod` 39/39 identical `[rust]`.
   - Gate 2 (`--only rust`): Batch 4 15 specs (118 examples, 0 regressions) + Batch 5 5 specs (54 examples, 0 failures: `assignments_batch_edit_dates_spec` 2/0, `assignments_discussion_spec` 5/0 3p, `course_wiki_page_assign_to_spec` 19/0, `discussions_overrides_spec` 9/0 2p, `quizzes_show_assign_to_spec` 19/0).
   - Gate 4: `mut_b4.patch` caught (`13/16` vs `15/16` in `b4_params`); `mut_b5.patch` caught `lod file diff_files get` (`8/11` vs `9/11` in `b5_checkpoints`).
5. **Combined final commit (`assignments: port remaining in-area fallbacks (B3-B6)`) — Batch 6 slice**
   - Ported remaining in-area fallbacks in `pages.rs`, `unregistered.rs`, `peer_assign.rs`, `rubric_views.rs`, `index_page.rs`, and 5 templates (`250 -> 196` `Fallback(` sites; **0 in-area sites remaining**).
   - Ported classic student sidebar peer reviews (`anonymous_submissions/:id`), anonymous comment author checks, wiki_page redirects, `peer_reviews` search/pagination/`can_add_pronouns` gating, section-limited TA visibility in `user_index` and `assign_peer_review`, LIKE-escaped duplicate titles, non-numeric edit/new prefill defaults, and `OutcomeFriendlyDescription` rubric views.
   - Gate 1: `w20 show` 39/39 `[rust]`, `w20 syllabus` 16/16 `[rust]`, `w20 periods` 39/39 `[rust]`, `w21 b1` 32/32 `[rust]`, `b6_pages` 14/17 identical (only 3 pre-existing diffs: `api::serve_json` `cache-control`/404 content-type on `assign_peer_reviews`/`assign_peer_review`, and `canvas-serializers` `5` vs `5.0` rubric float on `user_index` visible).
   - Gate 2 (`--only rust`): 9 specs (163 examples, 0 failures: `assignments_show_assign_to_spec` 26/0, `assignments_student_spec` 35/0, `assignments_student_observer_spec` 4/0, `assignments_peer_reviews_spec` 30/0, `assignments_rubrics_spec` 33/0, `syllabus_features_spec` 8/0, `syllabus_teacher_spec` 11/0 2p, `assignment_locked_spec` 7/0, `student_comment_spec` 9/0).
   - Gate 4: `mut_b6.patch` caught `show outcome friendly description stu` (`13/17` vs `14/17` in `b6_pages`).

## Gates

All gates ran on slot 6 against the incremental `--profile gate` musl binary.

- **Write safety** (`python3 -B rust/scripts/write-safety/check.py`): `0 fallback(s) after a write`.
- **Gate 1 (HTTP + full DB row diff, slot 6)**:
  - `w20 show`: **39/39** `[rust]`, `w20 syllabus`: **16/16** `[rust]`, `w20 periods`: **39/39** `[rust]`, `w20 valid`: **30/30** `[rust]`, `w20 ovr`: **3/3** `[rust]`, `w20 lod`: **39/39** `[rust]`, `w20 groups`: **9/11** `[rust]`.
  - `w21 b1`: **32/32** `[rust]`.
  - `g2` (`b2_lod`, `b2_pr`, `b2_groups`, `b2_misc`): all in-area cases `[rust]`.
  - `g3`: `b3_index` **15/15** `[rust]`, `b3_freezer` **3/3** `[rust]`, `b3_overrides` **12/12** `[rust]`, `b3_web` **11/11** status+body `[rust]` (7/11 full row identical).
  - `g4`: `b4_destroy` **3/3** `[rust]`, `b4_params` **15/16** identical `[rust]` (16th differs only on PG `jsonb` key order in `versions.yaml`), `b4_submittable` **2/2** status+body+model rows `[rust]`.
  - `g5`: `b5_checkpoints` **9/11** identical `[rust]` (11/11 status+body+model rows; 2 row diffs: `scheduled_smart_alerts` serial ID and Rails `Attachment#infer_encoding` delayed job).
  - `g6`: `b6_pages` **14/17** identical (3 pre-existing diffs: `api::serve_json` `cache-control`/404 content-type on `assign_peer_reviews`/`assign_peer_review`, and `canvas-serializers` `5` vs `5.0` float on `user_index` visible).
- **Gate 2 baseline (`--only external`)**: 68 spec files baselined (1,197 examples total, 59 files at 0 failures, 17 pre-existing Rails-alone failures across 9 files).
- **Gate 2 (`--only rust`)**: 0 regressions across all batches (Batch 1: 5 specs; Batch 2: 8 specs; Batch 3: 13 specs / 243 examples / 0 failures; Batch 4: 15 specs / 118 examples / 0 regressions; Batch 5: 5 specs / 54 examples / 0 failures; Batch 6: 9 specs / 163 examples / 0 failures; final sweep: `integration/assignments_spec` 32/1 pre-existing `:430`, `assignments_create_edit_assign_to_spec` 22/0, `selenium/assignments/assignments_spec` 122/3 pre-existing `:1318,:1326,:1415` — 1,537 `served="rust"`, 0 `served="proxy"`; additional sweep: `da_assignments_spec` 21/0, `assignments_quick_add_spec` 9/0 1p, `assignments_peer_reviews_student_spec` 54/0, `assignments_group_spec` 25/0).
- **Gate 4 (negative controls via `rust/scripts/gate4.sh`, slot 6)**:
  - Batch 1 (`mut_b1`): 7/32 flipped in `w21 b1`.
  - Batch 2 (`mut_b2`): flipped in `g2`.
  - Batch 3 (`mut_b3`): `bucket past stu` flipped (`14/15` vs `15/15`) in `b3_index`.
  - Batch 4 (`mut_b4.patch`): 2 cases flipped (`13/16` vs `15/16`) in `b4_params`.
  - Batch 5 (`mut_b5.patch`): `lod file diff_files get` flipped (`8/11` vs `9/11`) in `b5_checkpoints`.
  - Batch 6 (`mut_b6.patch`): `show outcome friendly description stu` flipped (`13/17` vs `14/17`) in `b6_pages`.

## Left

Total remaining `Fallback(` sites in `routes/assignments*`: **196** (0 in-area; all external).

| External Owner (`rust/docs/wave21.md`) | Count | Representative Scope |
|---|---:|---|
| `lti-tools` | 51 | LTI external tools, New Quizzes (`quiz_lti`), plagiarism/Turnitin/VeriCite, asset processors, homework/menu tool launches |
| `discussions` | 32 | Graded discussion topics, checkpoints creation/multi-tag conversion, discussion sub-assignments & topic validation callers |
| `modules` | 21 | Grading periods, context module items/prerequisites/locks, Mastery Paths / Conditional Release |
| `submissions` | 20 | SubmissionLifecycleManager (SLM) edge cases, submission regrade/comment/anonymized grade edge cases |
| `quizzes` | 19 | Classic quizzes overrides, quiz sync_overrides caller, quiz show/update edge cases |
| `accounts-shell` | 17 | Non-English locales, Horizon/Career/K5 homeroom, borderless/embedded layout, ajax-loader asset, JWT HMAC |
| `calendar-notify` | 14 | Broadcast notifications (`any_notifications_exist`) & alert scheduling |
| `rubrics-misc` | 7 | Rubric associations (destroy cascade, cross-context rubrics, enhanced rubrics, rubric self-assessment) |
| `files` | 6 | Kaltura media recording, annotatable attachment uploads, file storage edge cases |
| `groups` | 4 | Accessibility scan helpers (`canvas_a11y`) & differentiation tag / group edge cases |
| `auth-jwt` | 3 | Non-numeric / cross-shard ID parsing (`api::find`) & session-state login redirects |
| `graphql-b` | 2 | GraphQL `sync_overrides` validation callers (`check_new_topic_overrides`, `prepare_sync_assignment_overrides`) |

### Per-Owner Site Inventory

- **`accounts-shell` (17)**:
  - `assignments/pages.rs` (L1583, L2391, L2472, L2667, L2723, L3195, L3313, L3346, L3382, L3389, L3470, L3724, L3885, L5429, L5507, L5692, L6875): `ajax-loader-small.gif asset`; `assignments HTML 404 error page borderless`; `assignments enhanced edit in a locale`; `assignments#edit horizon course`; `assignments#show horizon course`; `assignments#show non-html format, load_canvas_career` (+8 more)
- **`auth-jwt` (3)**:
  - `assignments.rs` (L592): `non-numeric id`
  - `assignments/unregistered.rs` (L1385, L1754): `assignments login redirect with session state`
- **`calendar-notify` (14)**:
  - `assignments/api_crud.rs` (L1935, L2766, L2801, L3585): `assignment create broadcast notifications`; `assignment update broadcast notifications`; `assignment update date ordering validation`; `assignment update unmodeled date`
  - `assignments/checkpoint_dates.rs` (L55): `learning_object_dates update assignment notifications`
  - `assignments/checkpoints.rs` (L53): `checkpoints created notification`
  - `assignments/date_details.rs` (L1637): `learning_object_dates update assignment override notifications`
  - `assignments/overrides.rs` (L1366, L1641, L2151, L2444): `override batch_create broadcast notifications`; `override batch_update broadcast notifications`; `override create broadcast notifications`; `override update broadcast notifications`
  - `assignments/peer_assign.rs` (L48): `let fb = |why| Err(Fallback(why));`
  - `assignments/unregistered.rs` (L455, L1609): `assignments#assign_peer_review complex side effects`; `assignments_api#duplicate notifications`
- **`discussions` (32)**:
  - `assignments/api_crud.rs` (L1706, L1858, L2829, L3270, L3436, L3541, L4321, L4331, L4339): `assignment destroy cascading submissions or linked items`; `assignment destroy graded topic stream items job`; `assignment update checkpointed parent sync`; `assignment update topic peer review sub assignment`; `discussions topic assignment create override validation`; `discussions topic assignment create validation errors` (+2 more)
  - `assignments/checkpoint_dates.rs` (L58, L63, L70, L73, L96): `checkpoint update creates a checkpoint`; `learning_object_dates checkpoint parent`; `learning_object_dates checkpoint parent state`; `learning_object_dates checkpoint parent topic`; `learning_object_dates checkpoint required replies`
  - `assignments/checkpoints.rs` (L464, L1084, L1221): `checkpoint update creates a checkpoint`; `convert_tag_overrides checkpointed student in several tags`
  - `assignments/date_details.rs` (L1414): `learning_object_dates update assignment checkpoints`
  - `assignments/duplicate.rs` (L49, L53): `assignment duplicate sub-assignments`
  - `assignments/overrides.rs` (L1363, L1592, L2158, L2450): `override batch_create sub-assignments`; `override batch_update sub-assignments`; `override create sub-assignments`; `override update sub-assignments`
  - `assignments/page_assignment.rs` (L28): `let fb = |why| Err(Fallback(why));`
  - `assignments/pages.rs` (L4844): `.map_err(|e| Fallback(e.0))?,`
  - `assignments/submittable.rs` (L153, L156, L160, L164, L168, L179): `assignment update linked group or section topic`; `assignment update linked topic defaults`; `assignment update linked topic message`; `assignment update linked topic module item`; `assignment update linked topic publish state`; `assignment update linked topic stream visibility`
- **`files` (6)**:
  - `assignments/api_crud.rs` (L960, L1069, L1151, L1423): `annotatable copy row`; `assignment complex param annotatable_attachment_id`
  - `assignments/pages.rs` (L4174, L4462): `assignments#show kaltura media recording`
- **`graphql-b` (2)**:
  - `assignments/date_details.rs` (L133): `graphql topic sync_overrides validation`
  - `assignments/overrides.rs` (L3169): `graphql assignment sync_overrides validation error`
- **`groups` (4)**:
  - `assignments/unregistered.rs` (L929, L932, L1041, L1180): `.map_err(|canvas_a11y::Unsupported(why)| Fallback(why))?,`; `a11y account target missing`; `a11y course target missing`; `a11y issue metadata`
- **`lti-tools` (51)**:
  - `assignments/api_crud.rs` (L536, L594, L596, L602, L920, L939, L954, L965, L971, L976, L1013, L1268, L1271, L1274, L1344, L2526, L2540, L3014, L3021, L4861): `assignment complex param always_complex`; `assignment complex param asset_processors`; `assignment complex param external_tool_tag_attributes`; `assignment complex param false_or_blank`; `assignment complex param quiz_lti`; `assignment create external tool peer reviews` (+10 more)
  - `assignments/pages.rs` (L264, L2675, L2740, L3224, L3509, L4606, L4610, L4626, L5579, L5630, L5674, L5688, L5741, L5749, L6146, L7422, L7423, L7428, L7433, L7441): `assignment_menu tool base_url`; `assignment_menu tool icon`; `assignment_menu tool id`; `assignment_menu tool launch_method`; `assignment_menu tool url query`; `assignments#edit 404 quiz_lti` (+14 more)
  - `assignments/pages/tool_page.rs` (L339, L342, L348, L352, L356, L359, L364, L387): `assignments#show external_tool active rubric`; `assignments#show external_tool display or module item`; `assignments#show external_tool enhanced rubrics`; `assignments#show external_tool quiz_lti`; `assignments#show external_tool submission sidebar`; `assignments#show homework_submission tool rows` (+2 more)
  - `assignments/resource_links.rs` (L135): `assignment update 1.3 without a primary resource link`
  - `assignments/web_actions.rs` (L169, L754): `assignments#create web quiz_lti 1.3`; `external_content#success html view`
- **`modules` (21)**:
  - `assignments/api_crud.rs` (L1311, L2551, L2554, L4855): `assignment create grading periods`; `assignment update grading periods`; `assignment update linked submittable or module tag`; `quizzes2 assignment grading periods`
  - `assignments/checkpoint_dates.rs` (L52): `learning_object_dates update assignment grading periods`
  - `assignments/date_details.rs` (L1421): `learning_object_dates update assignment grading periods`
  - `assignments/duplicate.rs` (L59): `Some(why) => return Err(Fallback(why)),`
  - `assignments/pages.rs` (L1263, L1772, L1774, L1780, L1816, L2747, L3061, L5924, L6053, L6580): `assignments#edit add_to_module`; `assignments#edit empty grading standard`; `assignments#edit grading standard context`; `assignments#edit grading standard data`; `assignments#edit grading standard upgrade_data`; `assignments#edit missing grading standard row` (+4 more)
  - `assignments/unregistered.rs` (L394, L449, L452, L459): `assignments_api#duplicate audit event`; `assignments_api#duplicate blueprint retry`; `assignments_api#duplicate retry target`; `assignments_api#duplicate unsupported side tables`
- **`quizzes` (19)**:
  - `assignments/api_crud.rs` (L1337, L1722, L2718, L4867): `assignment create non-simple submission_types`; `assignment update non-simple submission_types`; `quizzes2 assignment SIS grade export`
  - `assignments/date_details.rs` (L184, L198, L2323, L2346): `learning_object_dates update quiz complex`; `learning_object_dates update quiz post_to_sis overrides`; `quiz override batch quiz`; `quizzes sync_overrides validation`
  - `assignments/submittable.rs` (L109, L112, L115, L119): `assignment update linked quiz description`; `assignment update linked quiz publish state`; `assignment update linked quiz type`; `assignment update linked quiz with questions`
  - `assignments/unregistered.rs` (L439, L1863, L1867, L1876, L1879, L1892, L1995): `assignments publish_quizzes non-unpublished state`; `assignments quiz publish SLM edge case`; `assignments quiz publish course edge case`; `assignments quiz publish linked submittable`; `assignments unpublish_quizzes cannot unpublish`; `assignments_api quiz_json render` (+1 more)
- **`rubrics-misc` (7)**:
  - `assignments/api_crud.rs` (L4342, L4347): `assignment destroy rubric association`
  - `assignments/rubric_views.rs` (L101): `assignments#show cross-context rubric`
  - `assignments/unregistered.rs` (L599, L605, L616, L1474): `assignments#rubric_data cross-context rubric`; `assignments_api#retry_alignment_clone missing assignment`; `assignments_api#retry_alignment_clone outcomes service enabled`; `assignments_api#retry_alignment_clone target params`
- **`submissions` (20)**:
  - `assignments.rs` (L79, L1109): `canvas_db::assignment_versions::VersionError::Unsupported(why) => Fallback(why),`; `return Err(Fallback(caller));`
  - `assignments/api_crud.rs` (L1950, L2665, L2966, L2994, L3260, L4872): `assignment create test_mode sync SLM edge case`; `assignment moderated grading with date changes`; `assignment update grading_standard graded submissions`; `assignment update test_mode sync SLM edge case`; `quizzes2 assignment SLM edge case`
  - `assignments/checkpoints.rs` (L56): `checkpoints SLM edge case`
  - `assignments/date_details.rs` (L1681, L2440, L2656): `convert_tag_overrides test_mode sync SLM edge case`; `date_details assignment test_mode sync SLM edge case`; `date_details quiz test_mode sync SLM edge case`
  - `assignments/duplicate.rs` (L65): `assignment duplicate test_mode sync SLM edge case`
  - `assignments/overrides.rs` (L1417, L1651, L1872, L2172, L2465): `override batch_create test_mode sync SLM edge case`; `override batch_update test_mode sync SLM edge case`; `override create test_mode sync SLM edge case`; `override destroy test_mode sync SLM edge case`; `override update test_mode sync SLM edge case`
  - `assignments/unregistered.rs` (L464): `assignments_api#duplicate test_mode sync SLM edge case`
  - `assignments/web_actions.rs` (L405): `canvas_db::submissions_grading::GradeError::Fallback(r) => Fallback(r),`

