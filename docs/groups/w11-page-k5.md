# Wave 11: page-k5 (slot 1)

Moved **65** CP10 K-5/homeroom fallbacks across 8 commits (all 4 targets landed; 0 leftovers).

## Actions ported & commits
- `1bb25fe6fea` (**9** CP10 reqs): `GET /calendar` (5), `GET /calendar2` (2), `GET /accounts/:id/settings` (2) via `Shell::load_k5` + K-5 friendly course names.
- `acdbbd0563a`, `dd202a402ec`, `28761f7deac` (**25** CP10 reqs): K-5 discussions (12), assignments/syllabus `"Important Info"` (8), submissions show (3), homeroom `GET /courses/:id` (2) via `elementary_homeroom_nav_tabs`, `CourseShell::load_k5`/`page_k5_mode`, `course_show_k5_homeroom`, plus MCC `CREATE_COURSES_PERMISSIONS` on `courses#index`.
- `7004a95cbcf`, `6e6981c510b` (**17** CP10 reqs): `GET /courses/:id/settings` K-5 subject & homeroom branches (10 `k5 user`, 7 `k5 course`): friendly name, color, banner/card image, homeroom sync/synced subjects, K-5 `sortable_tabs`, homeroom tab/option hiding, MCC copy button check.
- `0c491f80ace`, `ecced2f2448` (**14** CP10 reqs): `k5 account with course creation settings` (12: `/` 7, `/courses` 3, `/courses/:id/settings` 2) via `Policy::active_k5_enrollments` + `Shell` cleanup; `GET /api/v1/users/:id/profile` `user_profile k5 account` (2).
- **Remaining fallbacks (out of scope)**: `GET /courses/:id/calendar_events/new` (1, unported route), `GET /courses` invited enrollments (2, non-K-5), `horizon_course` (~10), `user_profile` linked-observer K-5 guard.

## Gates
- **Gate 1 (HTTP parity)**: `w11_cal_acct_diff.sh` **8/8**; `w11_subpages_diff.sh` 28 `served="rust"` / 0 K-5 fallbacks & 0 K-5 ENV diffs (`hr_home_teacher` byte-identical; non-identical cases only pre-existing non-K-5 diffs & stylesheet order); `w11_settings_diff.sh` **7/7**; `w11_creation_diff.sh` **12/12** (refused users verified; HTML attr-order canonicalized on settings/creation).
- **Gate 2 (check suite, Rust mode)**: `calendar2_event_create_spec` 42/42; `admin_settings_tab_spec` 36/36; `k5_important_dates_teacher_spec` 27/27; `k5_course_dashboard_student_spec` 24/24; `k5_course_dashboard_teacher_spec` 30/30; `k5_dashboard_teacher_spec` 40/40; `k5_dashboard_admin_spec` 10/10; `course_index_spec` 18/18; `user_profiles_api_spec` 12/12; `course_settings_spec` 53/53 (`:812` link validator fails identically in both `rust` and `external`: expected 3, got 4 broken links).
- **Gate 3 (Rust logs)**: 0 `k5 user` / `k5 course` / `k5 account with course creation settings` / `user_profile k5 account` fallbacks on all ported routes (`58 /courses/:id/settings`, `58+36 /courses/:id`, `43 /`, `26 /courses`, `9 /api/v1/users/:id/profile`, `6 /calendar`, `4 assignments/edit`, `3 discussion_topics/:id` `served="rust"`).
- **Gate 4 (negative control)**: inverting `k5_user` in `profile_api.rs` failed `user_profiles_api_spec.rb:273` and `:292` (2/2 failures); reverted and restored.

## Cost & shared-layer changes
| Field | Value |
|---|---|
| Wall-clock (UTC) | `2026-11-27T08:53:08Z` – `2026-11-27T11:48Z` |
| Rust lines added | `+1706 / -604` in `rust/crates/` (`+2697 / -604` incl. Gate 1 scripts), 0 new deps |
| Commits | `1bb25fe6fea`, `ecced2f2448`, `7004a95cbcf`, `0c491f80ace`, `acdbbd0563a`, `dd202a402ec`, `6e6981c510b`, `28761f7deac` |
| Shared-layer changes | `db/src/k5_rows.rs` + `policy/src/account.rs` (`7004a95cbcf`); `page/{nav,context}.rs` (`acdbbd0563a`); `page/shell.rs` (`0c491f80ace`) |
| What slowed us | Pre-batch `/scratch/wt/commit.lock` queue (~25 commits, ~40m wait before batched `commit-paths.sh` landed) and host CPU contention on musl release builds |
