# Route group `audit`

**Ported (17 of 17):** `authentication_audit_api` (`for_user`, `for_account`, `for_login`), `course_audit_api` (`for_course`, `for_account`), and all 12 `grade_change_audit_api` actions (`for_assignment`, `for_course`, `for_student`, `for_grader`, `for_course_and_other_parameters`, plus `/courses/:course_id/...` and `/assignments/:assignment_id` variants). Reuses `canvas-serializers` (`account_json`, `course_json`, `user_json_in_account`, `AssignmentView::assignments_json`), `canvas-policy`, `canvas-flags`, and `canvas-db`.
**Not ported:** none (0 of 17).
**Fallbacks (named):** multi-shard queries / cross-shard ids, non-UTC timezones (`user`/`account`/`default`), non-English locale, unparsed `start_time`/`end_time`, non-numeric AR ids with leading digits, SIS/UUID `api_find` on users/assignments, `grade_change` override with custom `grading_standard`, `assignment_id=override` without `course_id`, non-course assignment grade changes, mixed override + assignment courses, and any `Unported` from `canvas-serializers`.

## Gates
1. **HTTP parity** (`rust/scripts/audit/run_http_diff.sh`): 196 of 196 identical across all 17 routes (status, `Link`/ETag/304/cache headers, body bytes, plain JSON and `canvas-string-ids`, bookmarks, filters, 400/401/403/404). Allowed difference: `linked` arrays normalized by `id` (36 responses) because Rails omits `ORDER BY` on `WHERE id IN (...)` while Rust orders by `id`/`request_id` for deterministic ETags; all per-object keys, order, and values match byte-for-byte. Rust served 316 of 328 requests (12 fallbacks, all `grade_change mixed override and assignment courses`).
2. **Check suite** (`rust/scripts/audit/run_gate2.sh`, slot 2, all 10 audit-touching files, 196 check-suite examples), Rust vs Rails-only in one session: `authentication_audit_api` 48/48 and 48/48, `course_audit_api` 9/9 and 9/9, `grade_change_audit_api` 39/39 and 39/39, `gbhistory_calendar` 2/2 and 2/2, `gbhistory_pagination` 1/1 and 1/1, `gradebook_history` 5/5 and 5/5, `grade_override` 12/12 and 12/12, `gradebook_controls` 20/20 and 20/20, `srgb` 21/21 and 21/21, `admin_tools` 39/39 and 39/39. Total: **196/196 Rust, 196/196 Rails-only** (0 failures in either mode).
3. **Served by Rust** during gate 2: **255 of 263** `/api/v1/audit/` requests (**97.0%**): authentication 58/58, course 32/32, grade_change 165/173. All 8 fallbacks: `grade_change override custom grading_standard`.
4. **Negative control:** returning `"events": []` in `audit/auth.rs` failed 15 of 48 examples in `authentication_audit_api_spec.rb` (`:121`, `:211`, `:215`, `:219`, `:238`, `:252`, `:274`, `:279`, `:284`, `:289`, `:294`, `:299`, `:490`, `:500`, `:596`). After revert, 48/48 pass.

## Cost
| | |
|---|---|
| Wall clock (UTC) | 2026-11-23T20:22:07Z to 2026-11-23T21:35:39Z |
| Ruby lines covered | 1752 (917 code), per route-groups.md |
| Rust lines added | 3408 (db 739, routes 2604, serializers 62, reg 3); scripts 618 |
| Commits | 889fa13bcd9, 00d53c6f53a, 63af8b04d09, d2917366fce, e38542146ae, ba00b400595, 746fe145007, 57e8b5a057d, ed88bc3e927, 33c107c43de, and this report |
| Shared-layer changes | `889fa13bcd9` `canvas-serializers`: backwards-compatible `View::user_json_in_account` for account-context `users_json`. |

**What blocked or slowed me:** another worker's `outcomes_rubrics_writes.rs` broke compilation on HEAD, so I built in a detached worktree (`/scratch/wt/audit`). `AssignmentView::assignments_json` landed mid-run, enabling Rust to serve assignment-backed grade-change events directly. `BookmarkedCollection` `rel="last"`, Rails' `route_args` query ordering on `for_course_and_other_parameters`, and `in_closed_grading_period` key order needed parity fixes caught by Gate 1.
