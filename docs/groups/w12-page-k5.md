# Wave 12: page-k5 (slot 1)

Moved all **14** cp11 requests in my area: `horizon or homeroom course` (11), `k5 user` (3). No blockers left.

## Commits
- `9c758b019ba` (shared `page/`, opt-in): `CourseShell::load_opts(.., LoadOpts { any_root, k5, horizon })`. A horizon shell gets `horizon_course_nav_tabs` (no Home, Rubrics, Outcomes, Collaborations or Discussions; Syllabus becomes Overview), `ENV.horizon_course`, `#back_to_units` and "View as Learner". Other loaders still fall back. If `horizon_course` is set but the account flag is off, the course loads as classic.
- `be43c67c6f0` (**11**): horizon modules index (5), discussion show/edit/new redirect to modules (3), wiki index (1), syllabus (1), settings (1, plus the `horizon_toggle` bundle).
- `b981dc58f18` (**1**): `calendar_events#new` for K-5 users. `6ebd25ce05a` (**2**): submission preview frame for K-5 users. Neither controller has K5Mode.
- `00ad8a2f104`: restores `5467c0a64cd`'s `assignments/pages.rs` changes. `be43c67c6f0` dropped them because `commit-paths.sh` commits whole-file snapshots.

## Gates
- **1**: `w12_horizon_diff.sh` 12/17, `w12_k5_diff.sh` 6/10. Every non-identical case has the same diff lines as its classic-course control (pre-existing, other owners): no student-view button and the deferred-bundle order on syllabus and topic show; CSS order and iframe on submission show; no crumbs block on the preview. With that block removed, the K-5 preview matches Rails exactly, ENV included. Refused users (outsider, student) match.
- **2** (Rust, check-suite ids): estimated_duration 4/4, syllabus_teacher 9/9, wiki_page_teacher 10/10, topic_show 35/35, course_settings 54/54, k5_important_dates_teacher 27/27, discussions_new 59/59, discussions_edit 70/70, assignments_submissions_student 36/36.
- **3**: 0 target fallbacks (rust 3301, proxy 139, none mine). Rust served modules 13, syllabus 14, pages 8, settings 54, topic show/edit/new 111/66/58, and the preview example's 3 requests.
- **4**: keeping Home in horizon tabs failed `course_settings_spec.rb:399`. `:346` (RQD) also failed once; it passed in both good-binary runs, so I count it as a flake. Reverted.

## Cost
| Field | Value |
|---|---|
| Wall-clock (UTC) | `2026-11-27T15:21:50Z` – `2026-11-27T19:57Z` |
| Rust lines | +209 / -43 in `rust/crates`, +490 gate scripts, 0 deps |
| Shared / others' files | `page/{context,nav,env,layout,mod}.rs` and templates; horizon/K-5 branches only in discussions, modules, pages, assignments, settings, calendar, previews |
| Slowed by | load ~100, 2 OOM-killed builds, the snapshot revert (fixed) |
