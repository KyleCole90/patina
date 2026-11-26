# Wave 10: files-smalls (slot 14)

Moved ~185–190 cp9 proxied requests across 5 landed commits (1 shared-layer plugin-tab commit + 4 route-group commits). Unfinished Target F2 (`user /files` HTML + `files#show` JSON) draft notes are archived in `/scratch/wave10-leftovers/files-smalls/`.

## Targets done (commits & cp9 request counts)
1. `5448b6c8e8c` — `migrations: legacy import page and overview selective_data` (**44** cp9 reqs): ported legacy `content_migrations#index` HTML when `instui_for_import_page` is off (28 reqs) and `selective_data` formatting from `overview_attachment` JSON (16 reqs).
2. `a3cf23a0d6d` — `files: create_success callbacks and public_url.json` (**19** cp9 reqs): ported `create_success` upload callbacks for `ContentMigration`, `SisBatch`, and `Quizzes::QuizSubmission` (13 reqs), `GET /api/v1/files/:id/public_url.json` with `submission_id` authorization (6 reqs), and fixed Wave 9's swapped `user_course_membership_type(pool, cid, uid)` argument order in `course_files_html`. (Note: `POST .../quizzes/:id/submissions/self/files` (12 reqs) was concurrently landed by slot 12 in `2ddba5d2d45`, so we dropped the duplicate route before committing.)
3. `024c4966bc4` — `inbox: async conversation batch delayed job` (**18** cp9 reqs): enqueues `ConversationBatch#deliver` for `mode=async` on `POST /api/v1/conversations` and `POST /conversations`, returning `202` with `X-Conversation-Batch-Id` and `[]`.
4. `428c5f91198` — `page: support collaboration and conference plugin tabs` (**21** cp9 reqs; shared layer, backwards-compatible): added `has_collaborations`, `wimba_plugin`, and `bbb_plugin` fields plus `has_conference_plugin()` / `conference_tab_name()` (`"BigBlueButton Wimba"`, alphabetical by plugin id) on `CourseContent` in `nav_tabs.rs`, wired `page/nav.rs`, and relaxed `unported_tab_sources` for `etherpad`, `google_drive`, `wimba`, and `big_blue_button` (preserving fallbacks for LTI 2 apps, `conference_selection`, and other plugins).
5. `bd8705ce3ac` — `groups_collab: port collaborations and conferences HTML` (**~83–88** cp9 reqs): ported course `collaborations#index` (+ trailing `/`, 45 reqs incl. 4 unregistered), `course_lti_collaborations`, course `conferences#index` (37 reqs), `conferences#show` 302 redirect (2 reqs), and BBB conference API serialization with 9 `user_settings` keys (falling back when `conference_key && settings[:record]` or live BBB status requires external HTTP).

## Gate results
- **Gate 1 (HTTP parity)**:
  - `http_diff.sh` (Target B): 33/33 + 5/5 identical (0 diffs).
  - `cd_diff.sh` (Targets C & D): 14/14 identical (11 Target C + 3 Target D, 0 diffs; all `served="rust"`).
  - `f_diff.sh` (Target F1): 27/27 identical (0 diffs). Normalized 4 fields Rails builds without `ORDER BY` in `ConferencesController#web_index` (`ENV.groups`, `ENV.sections`, `ENV.group_user_ids_map.*`, `ENV.section_user_ids_map.*`).
- **Gate 2 (Check suite, `both-modes.sh --only "external rust"`)**:
  - Target B: `content_migrations_spec.rb` (22/0/2p vs 22/0/2p), `course_copy_spec.rb` (9/0 vs 9/0), `new_content_migrations_spec.rb` (20/0/2p vs 20/0/2p), `content_migrations_api_spec.rb` (79/15/5p vs 79/15/5p).
  - Targets C & D: `quiz_submission_files_spec.rb` (10/2 vs 10/2), `account_admin_sis_imports_spec.rb` (2/0 vs 2/0), `content_migrations_spec.rb` (22/0/2p vs 22/0/2p), `conversations_api_spec.rb` (140/2/21p vs 140/2/21p). Two unrelated pre-existing `EOFError` flakes occurred in the old `daf3e4fe67d` base build (`speedgrader_teacher_submission_spec.rb:384` `turnitin/resubmit` and `gradebook_message_students_who_spec.rb` `grouped=1` submissions).
  - Target F1: all **38/38** check-suite IDs across all 6 specs (`collaborations_{form_,}{student,teacher}_spec.rb`, `big_blue_button_conference_spec.rb`, `conference_spec.rb`) passed 0 failures in both modes after fixing `conference_section_user_ids` to include course `participating_admins` (matching `CourseSection#participants`). `cargo test -p canvas-web --lib table_tests` passed (0 collisions).
- **Gate 3 (`served="rust"` counts during Gate 2)**:
  - Target B: 48 `GET /courses/:id/content_migrations`, 23 `selective_data` `served="rust"`.
  - Targets C & D: 8 `create_success`, 2 `public_url.json`, 6+ `POST /conversations` & `/api/v1/conversations` `202` `served="rust"`.
  - Target F1: 30 `GET /courses/:id/conferences` (17 proxied: 13 POST web writes + 4 BBB external HTTP calls), 13 `GET /courses/:id/collaborations`, 2 `GET /courses/:id/conferences/:id` `served="rust"`; 0 `LTI 2 apps or plugin settings` fallbacks.
- **Gate 4 (Negative control)**: temporarily broke `course_collaborations_html` to return HTTP 500; `both-modes.sh --only "rust" "spec/selenium/collaborations/collaborations_student_spec.rb[1:1:2:1]"` failed (`1 example, 1 failure`, `NoSuchElementError: #content`); reverted cleanly.

## What's left & why
- **`GroupShell` + group pages** (`groups/:id/files` 52, `groups/show` 21, group collaborations/conferences ~12): needs a shared `GroupShell` layout helper.
- **`user /files` HTML (14) + `files#show` JSON (19)**: drafted in `/scratch/wave10-leftovers/files-smalls/`; omitted due to timebox.
- **`media_attachments_iframe` (54)**: Rails 500s in-process (stubbed Kaltura); keep fallback.
- **`upload via url` (37)**: enqueues serialized Ruby YAML executor; keep fallback.
- **`eportfolio` HTML (28)**, **`conferences web write / BBB plugin` (17)**, **`jobs#index` site_admin (13)**, **`groups_collab` SLM membership hooks (13)**, **`safer files domain redirect` / `safe_files_jti` (9, Redis-dependent)**, **`audit` custom grading_standard (8)**: not started.

## Security
- Every Gate 1 script tests refused users (outsider, anonymous, wrong attachment/context, bad UUID).
- `public_url.json` enforces `submission_id` attachment ownership and read permissions before returning a signed verifier URL.
- Collaborations and conferences HTML check course `read` and tab enablement before rendering; unauthorized/tab-disabled requests fall back to Rails rather than widening visibility. All redirects use `crate::redirect::found`.

## Cost
| Item | Value |
|---|---|
| Wall-clock (UTC) | `19:36Z` – `23:33Z` (work finished `21:54Z`; +99m draining shared commit lock) |
| Ruby lines covered (`route-groups.md`) | `files` 4,892 (2,874 code), `groups-collab` 7,567 (4,640), `migrations` 7,579 (4,743), `inbox` 3,031 (1,697), `sis-jobs` 3,905 (2,042) |
| Rust lines added (5 commits) | `+2,445 / -150` across `.rs` files (`+3,330 / -184` incl. Gate 1 suites) |
| Commit SHAs | `5448b6c8e8c`, `a3cf23a0d6d`, `024c4966bc4`, `428c5f91198`, `bd8705ce3ac` |
| Shared-layer changes | `428c5f91198` (`crates/db/src/nav_tabs.rs`, `crates/web/src/page/nav.rs`, backwards-compatible) |
| Blockers / slowdowns | 45-deep shared `/scratch/wt/commit.lock` queue (~1.5–7m per commit) and high host CPU contention; concurrent slot 12 route commit (`2ddba5d2d45`) required dropping duplicate quiz preflight route before committing Target C |
