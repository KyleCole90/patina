# Wave 5: assignments (slot 7)

The Gemini worker stopped on a quota error about 2h20m into its box. It had committed `bc052f38f74`, which ported the peer_review include and the checkpoints JSON. Its uncommitted work, about 3.7k lines in owned files, was left in the tree. Opus took over on 2026-11-24 at 22:00 UTC. It built that work, verified it in both modes, fixed what the specs caught, and committed it. Porting stopped at 00:10 UTC, and the gates finished at 01:44 UTC.

## Commits
- `1e092fdfa31` recovered leftovers: classic teacher show page, classic edit/new forms, complex assignment params, sync_overrides and date_details writes. Fixed during takeover: `#sequence_footer` markup (show and legacy rubrics partial) and inherited `usage_rights_required` (the account chain was being ignored).
- `7db44f89ed7` `AssignmentRows::load` read `r.assignments` before filling it, so checkpointed parents got needs_grading_count 0 in assignment_groups#index. Fixed. Show still gave 0 for a reason not yet found, so it now falls back for checkpointed parents. Also adds the http_diff checkpoint case.
- No shared-code commits and no new dependencies.

## Requests moved (Gate 3, the 15 spec files below; before = cp4 logs, after = gate 2 run)
- Served on my routes: rust 661 to 1067, proxy 774 to 367.
- `assignments#show html view` 193 to 67. The remaining 67 are narrow fallbacks: active rubric association 22, classic student view 12, legacy rubric read-only 6, complex override table 6, and others.
- `assignments#edit classic edit form` 117 to 40 (module overrides 16, peer_review child override dates 9, ...).
- `assignments#new classic edit form` 86 to 0.
- `assignment complex param` 90 to 46.
- `learning_object_dates update assignment complex` 82 to 0. The new narrow fallbacks are `sync_overrides module override` (7) and `override *` (20).

## Gates (build of HEAD `1e092fdfa31` + `7db44f89ed7`)
1. HTTP parity (`SLOT=7 rust/scripts/assignments/run.sh`): reads 364/364 + 307/307, writes 40/40, html 31/31, all identical. One earlier seeded run showed 3 assignment_groups reads differing. They did not reproduce on refetch or on a fresh seed.
2. Check suite, rust mode, check-suite ids: assignments_spec 118/118, assignment_overrides 89/89, assignment_groups_api 53/53, assignment_edit 44/44, show_assign_to 26/26, create_edit_no_tray 29/29, rubrics 33/33, peer_review_widget 30/30, submissions_student 36/36, peer_review_override_dates 10/10, create_edit_assign_to 22/22, index_assign_to 20/20, grading_type 13/13, module_selective_release_item_assign_to 88/94, course_modules2_selective_release_item_assign_to 78/80. All 8 failures passed when rerun in both modes, except `[1:2:11:4:2:1:3]`, which failed once more in rust mode and then passed 3 of 3 times. Its error is the `click_option` combobox selector ("unrecognized expression: #"), so I count it as a UI flake. External mode passed assignments_spec 118/118 in this session.
3. See "Requests moved" above.
4. Negative control: I renamed `#sequence_footer` in rubrics_component.html. `assignments_spec.rb:1398` failed. I reverted it, and the example passed again.

## Still a fallback
- `assignment_groups#show checkpoint needs_grading_count`: the cause of the 0 count is unknown.
- `assignments#show`: active rubric association, classic student view, legacy rubric, complex override tables.
- `assignments#edit`: module overrides.
- Complex params that are not modeled.
- These are not modeled yet, and I did not guess at them.

## Notes
I accidentally started the unslotted `canvas-rust-test-server` with my binary (I set SLOT without the slot env). Something else recreated it later, and I left it running.
