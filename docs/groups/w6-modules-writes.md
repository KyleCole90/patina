# w6 modules-writes (slot 2)

Gemini started this worker, and an auth error cut it off about 3.5h in.
Opus (low effort) took over at 08:46 UTC and finished at 10:58 UTC.

## Leftovers
- The uncommitted Gemini work (3442 lines over 8 files) did not compile.
  It called about 40 db functions that were never written (web_writes,
  api_modules, assignment_info, overrides_and_rules: CR rule writes,
  item create/update, module update side effects). I discarded it.
  A copy is in /scratch/wave6-cancelled/modules-writes/.
- I kept the DA filter and checked it against Rails ContextModule#filter_tags_for_da.
  I fixed the discussion SQL: Enrollment.active is `<> 'deleted'`, and
  the graded-topic and section-visibility queries had extra filters.
- Dropped as unverified: the trailing-slash route (no parity run yet),
  POST .../done with _method, the empty student_id change, and the
  module_item show DA check (a guess at ContentTag#visible_to_user?).

## Target: DA filter (commit 23a3859665d)
Gate 3, the two API specs: `progression evaluation DA quiz/discussion` 7 -> 0.
`DA filter ...` in these specs went 5 -> 10. The requests now get further
and fall back in serializers/context_module.rs (item_sequence), which
another worker owns. `module_item show DA visibility check` stays at 1.

## Gates (slot 2; worktree at 9208d28d97b plus this change; commit-guard built HEAD)
1. modules http_diff: reads 232/240 identical, writes 42/42. The 8 diffs
   are assignment_info and estimated_duration_info. Their parsed JSON is
   equal and only the object key order differs. I did not check whether HEAD already had this.
2. context_modules_api_spec 98/98 and context_module_items_api_spec 121/121,
   in both the external and the rust run.
3. Rust run: 135 served by Rust, 127 fallbacks. Top fallbacks: module_items_api
   update write 24, create write 20, context_modules_api update side
   effects 17, content_details quiz/discussion 12, DA filter (serializer) 10.
4. I set `Assignment => true` in filter_tags_for_da. Then items_api_spec:1938
   "excludes unassigned assignments" failed. I reverted the change.

## Not done (nothing ported yet)
add_item, update, update_item, module_items_api update and create,
update side effects, item_sequence mastery_paths, POST /courses/:id/modules/.
Shared-code commits: none.
