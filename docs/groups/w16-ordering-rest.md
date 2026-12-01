# Wave 16: ordering-rest (slot 2)

2026-12-01 04:46 to 10:30 UTC. All 23 cp15 proxied requests in the row moved: 4 code commits plus 3 shared core commits.

**Finding.** These images build Ruby 3.4 with `HAVE_GNU_QSORT_R`, so `sort` and non-numeric `sort_by` use glibc's merge sort, which is stable. Only `sort_by` over Integer/Float keys is unstable (n > 16). Each of this row's "unstable sort" blockers was really unordered SQL (rule 1) or a sort by ICU keys.

**Commits** (cp15 requests moved)
- `553c91d3229` (shared): `core::ruby_sort`, a port of `rb_uniform_intro_sort_2`, tested against Ruby 3.4.13 orders. No target ended up needing it.
- `60686dd970c`, `087932c8e12` (shared): `core::icu_collation`, the ICU 70 bytes that `Canvas::ICU.collation_key` gives. ICU4X builds the key; primary weights come from an ICU 70 table captured from Rails. Covers printable ASCII (with a `W` tertiary patch) and numbers up to about 1M; anything else returns None and goes to Rails. 2,224 Rails-keyed strings are in the test, 0 differ. Postgres has no sort-key function. **New dependency: `icu_collator` 2.4.**
- `4534fa96325` (5): appointment group groups. Rails sorts by `[collation_key(name), id]`, so there are no ties. All-nil names sort by id; a nil/named mix goes to Rails (it answers 500).
- `2983ce6b2ae` (4): lti_apps index and launch_definitions bookmarked pages. Items come in `BookmarkedCollection.merge` order, and the JSONToken bookmark with the binary key is written and read. This also fixes single-page order, which was sorted by lowercased name.
- `6f99cc75d89` (2): profile access tokens and users#show enrollment ties read the rows with Rails' own unordered scan; ties keep that order.
- `b09511205bd` (12): the assignments#show override table, as `dates_hash_visible_to` for a viewer with full visibility. It runs Rails' two unordered queries and handles module overrides, unassigned items, Noop when conditional release is on, and Everyone. Also fixed (pre-existing): the sidebar due date (`assignment_overridden_for`) and the env key order. Override update returns `preloaded_student_ids` in Rails' DISTINCT pluck order.
- Parity scripts: `rust/scripts/ordering-rest/`. Own hunks in shared db files: `users_rows.rs`, `users_profile_form.rs`, `assignments_store.rs`.

**Gates** (final build on `915ad06698d` plus mine)
1. `run.sh <case>`, 3 runs per side; Rails always agreed with itself. asg 23/23 (11 spec scenarios, teacher and student, Noop with CR on and off, outsider). agg 10/10 (heap order not id order, pages, nil names, 403). lti 16/16 (`next` pages followed, W names). ushow 3/3 and tok 4/4 (heap order not id order). ovu 2/2: a write; each side's ids equal its own pre-request pluck. Masked: layout whitespace. tok warms Rails first, because the first visit writes the user.
2. Check-suite ids, external = rust: appointment_groups_api 47/0, assignment_overrides 89/0, lti_app_api 22/0, profile 51/0, temporary_enrollment 5/0, show_assign_to 26/0, no_tray_assign_to 29/0. assignment_edit 44/1: `:888` fails in both modes (peer review dates; not mine).
3. Served by Rust during gate 2: appointment group groups 6/6, lti_apps 303/303, users#show 1/1, assignments#show 74/74, profile/settings 40/41, override PUT 31/32. The 2 proxied belong to other areas (`user locale`, `module progression relock`).
4. Negative control: with unassigned overrides not skipped, asg gives 22/23 and `assignments_show_assign_to_spec.rb:410` fails. Reverted.

**Left.** No real blockers. New narrow fallbacks cover input the check suite doesn't send: names outside the ICU table, unusual bookmark tokens, and section-limited viewers of the override table and update.

**Cost.** Rust +1,005/-216 .rs (corpus fixtures not counted). 15-20 minutes per release build. The shared pre-commit hook fails in worktrees, so rebases went through patches.
