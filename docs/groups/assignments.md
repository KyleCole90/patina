# Route group `assignments`

**Ported (32 of 51 routed actions; 2,556 of 3,447 reqs, 74.2%):** `assignment_groups` (`index`, `reorder`, `reorder_assignments`); `assignment_groups_api` (`show`, `create`, `update`, `destroy`); `assignments_api` (`index`, `show`, `create`, `update`); `assignments` (`index` HTML, `destroy` API); `assignment_extensions#create`; `assignment_overrides` (`index`, `show`, `group_alias`, `section_alias`, `create`, `update`, `destroy`, `batch_retrieve`, `batch_create`, `batch_update`); `learning_object_dates#show` (assignments, pages, discussions, quizzes) and `learning_object_dates#update` (pages, discussions; assignments/quizzes run auth+404 then fall back).
**Not ported (19 of 51 actions, 891 reqs):** HTML pages `assignments#{show,edit,new,peer_reviews,show_moderate,syllabus,rubric}` (835 reqs), `assignments#{create,destroy,toggle_mute,assign_peer_reviews,delete_peer_review}` (32 reqs), `learning_object_dates#convert_tag_overrides_to_adhoc_overrides` (20 reqs), `external_content#{success,selection_test}` (4 reqs), `assignment_groups#create` HTML (1 req).
**Named fallbacks & security:** token `log_api_asset_access`, blueprint child `date_details`, observer visibility on differentiated assignments, `include[]=peer_review` (course-level flag), `LTI tools`, `assignment_json discussion_topic`, `grading_period_id`, SLM override updates, non-collaborative group overrides, `assignments#index` without default group. Both redirects in `overrides.rs` use `crate::redirect::found` (`3c06c4a55a9`); note Rails 8 sends empty `b''` on 302 `/api/v1/sections/:id/assignments/:id/override` whereas `crate::redirect::found` returns escaped HTML (left unchanged per parent).

## Gates (built on clean worktree of HEAD `3f1c46db6de`, `table_tests` pass, `/health_check` 200 OK)
1. **HTTP parity** (`SLOT=8 rust/scripts/assignments/run.sh`): **688 of 688 identical, 0 diffs** (`serializers-assignments` 364/364 reads; `assignments` 287/287 reads, 29/29 writes, 8/8 HTML). Allowed normalizations: `assignment_visibility` set order (Rails SQL UNION without `ORDER BY`), Rails 500 `error_report_id`, twin-fixture generated IDs/timestamps/UUIDs on writes, `ENV.AUTHENTICITY_TOKEN` on HTML. **549/688 (79.8%)** served by Rust; 0 server errors.
2. **Check suite** (`SLOT=8`, `external` vs `rust` in one session, **267/267 pass in both modes, 0 failures**, 475s Rails vs 431s Rust):
   - 4 API files (203 examples: `assignment_groups_api_spec` 53, `assignment_overrides_spec` 89, `assignment_extensions_controller_spec` 4, `user_content_spec` 57): 203/203 (227s) & 203/203 (141s).
   - 4 core Selenium files (55 examples: `assignments_group_spec` 25, `assignments_index_assign_to_spec` 20, `assignments_quick_add_spec` 8, `assignments_batch_edit_dates_spec` 2): 55/55 (195s) & 55/55 (186s).
   - **Checkpoint 2 (all 9 IDs in `owner-assignments.txt`):** 9/9 external (53s) & **9/9 rust (104s)** after `01743b85240`:
     - `spec/selenium/assignments/assignments_index_peer_review_spec.rb[1:8:1]`, `[1:8:2]`: fixed (`assignment_groups include peer_review` fallback for course-level flag) — PASS both.
     - `spec/selenium/differentiated_assignments/da_assignments_spec.rb[1:2:1:2]`, `da_quizzes_spec.rb[1:2:1:2]`, `refactored_specs/assignments_da_index_student_observer_spec.rb[1:2:1:1]`, `[1:5:1:1]`: fixed (`observer differentiated assignment visibility` fallback) — PASS both.
     - `spec/selenium/master_courses/blueprint_assignments_spec.rb[1:1:6]`, `[1:1:7]`, `[1:1:8]`: fixed (`date_details blueprint child course` fallback via `master_courses_child_subscriptions`) — PASS both.
3. **Served by Rust** during Gate 2: **254 of 366 `assignments` requests (69.4%)** (`625/876` = 71.3% overall; `GET /courses/:id/assignments` served 37 times by Rust; 0 errors). Top `assignments` fallbacks/unported (112): `log_api_asset_access on a token request` 30, `LTI tools` 15, `assignment_groups include peer_review` 6, `learning_object_dates update assignment` 6, unported `assignments#edit` 5, `assignment_json discussion_topic` 5, `observer differentiated assignment visibility` 4, `assignment_group update closed grading period check` 4, `assignment_overrides batch_update write` 4, `override update submissions SLM` 4, `assignments#index requires default assignment_group` 4, `grading_period_id` 4, `date_details blueprint child course` 3, `non_collaborative group` 3, unported `assignments#new` 3, `assignments#show` 2, `destroy cascading` 2, misc 4.
4. **Negative control:** returning `[]` in `assignment_groups_action` failed 4/4 check-suite examples (`assignment_groups_api_spec.rb:98,209,230,253`); after revert, 4/4 pass.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-23T22:38:18Z to 2026-11-24T02:47:30Z |
| Ruby lines covered | 22,827 (13,955 code), per `route-groups.md` |
| Rust added | 8,644 insertions / 47 deletions (`db/src/assignments_store.rs` 2,234, `web/src/routes/assignments*` 6,560 total / 5,857 added, `scripts/assignments/` 553) |
| Commits | `6d52ee45d69`, `acfca487ce1`, `d24502d4a44`, `a971a5d38df`, `a425802a114`, `3c06c4a55a9`, `f94a0556d23`, `c8ea4d15baa`, `54151ec6336`, `01743b85240`, and this report |
| Shared-layer changes | None (only `register-line.sh` entry `acfca487ce1` in `db/src/lib.rs`) |

**Blocked / slowed:** quota pause mid-run and slot 8 DB/server reset during the intervening full checkpoint-2 run required restarting slot 8 servers and re-seeding; concurrent musl release builds across workers extended compile times (~4 min each).
