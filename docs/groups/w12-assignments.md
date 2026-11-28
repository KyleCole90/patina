# Wave 12 worker: assignments (slot 7)

Window 2026-11-27T15:20Z to 2026-11-28T09:20Z, from HEAD `3b3029f95fe`. Ruby covered: assignments group, 22827 lines (13955 code).

| Commit | Ported (cp11 requests) |
|---|---|
| `5467c0a64cd` | blueprint MASTER_COURSE_DATA and locks, classic peer reviews page, #edit CR env (35) |
| `eb0c5ea53e8` | #index in grading-period courses (7) |
| `ca9526184b5` | shared: `Page.flash_now` (0) |
| `7ff7da8ff59` | #show flash redirect and notices, CR rules, re-upload form, group filter; group GP checks (36) |
| `77208b9bcaa` | module-locked classic page, account rubrics, module tag sync, progressions outdated (15, +8 modules-reported) |
| `f3ea67d51f5` | New Quizzes create/#new, unauthorized pages, deleted group set, annotation, destroys (35) |
| `d6bc7d50acf` | API order_by=due_at, override uniqueness 400s, default assignment tool env (6) |
| `c6b5d3a2f67` | fix: prerequisites_lookup bundle on module-locked page (2 rust-only failures, 0) |
| `977fa312184` | shared: `Page.immersive_reader_page` + layout mount point (0) |
| `77c49896877` | grading standards create/update, notification and post_to_sis creates, Time.zone, can-submit teachers, rqd grade, custom schemes on #edit, web group create, delete_peer_review JSON (15) |
| `c3020fad099` | #new/#edit under another root account, letter/gpa updates, moderated publish, group category change rules (7) |

Gates: every target has `rust/scripts/assignments/<target>/http_diff.sh` (twin courses + DB compare for writes), all identical on the final binary. both-modes.sh rust vs external on slot 7: same counts and failure lists for assignments (122/3), assignment_edit (44/0; one rust-only flake, 44/0 on rerun), context_modules_student (94/1), submissions_student (39/3), peer_reviews (30/0), grading_type (13/0), dashboard_teacher (16/0), coming_up (7/0), admin (4/0), syllabus_teacher (11/0), syllabus_features (8/3), no_tray (31/2), quiz_lti, quizzes, moderated_marking, modules2 add items, calendar2_month and the commit 1-5 specs. served="rust" checked in the slot 7 log (e.g. 46/46 #edit). Negative controls: NEGCTL text in Re-Upload Files (show_reupload 0/4), and r25 without the bundle fix (show_module_locked 8/10).

Blockers (stay fallbacks): LTI launch on #show external_tool (nondeterministic nonce); assign_peer_reviews (`sort_by { rand }`); override table / module overrides (no ORDER BY, unstable sort_by); #show homework_submission tools (LTI area: external_tool_json needs an API Call); external_tool_tag_attributes without content_id and external_content#success (LTI area); "Assignment Created" broadcasts (no notification delivery port); override relock (modules area: relock_progressions + evaluate_all_progressions); convert_tag and index saves of checkpointed discussions (discussions area: AdhocOverrideCreatorService, sub-assignment sync); linked submittable saves and non-simple submission_types creates (quizzes/discussions areas); toggle_mute (submissions-writes); annotation writes (files: clone_for); #syllabus html view (api_user_content, slot 17); HTML 404 in context (page-shell); plagiarism/turnitin/vericite (plugins). Not mine: legacy outcome sanitize (slot 13), non-numeric id (slot 3). Still proxied but unhit after `77208b9bcaa`: another course's rubric.

Cost: 18 h wall clock; Rust +3047/-788 lines (.rs/.html) over the 11 commits, parity scripts +3916; about 155 cp11 requests moved. Slowed by: shared build slots under OOM pressure (30-60 min builds), commit queue races (2 retries), and one self-inflicted queue block (a request without a message file, removed after 10 min). Incident: early on `pkill -f` on a shared build command line may have killed other slots' builds; since then only PIDs.
