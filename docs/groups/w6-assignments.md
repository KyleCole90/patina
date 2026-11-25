# Wave 6: assignments (slot 6)
Gemini run cut off by an auth error ~3.5h in, nothing committed. Opus
took over and recovered the leftovers (/scratch/wave6-cancelled/assignments/).
## Kept (verified both modes)
Observer differentiated visibility (index, groups, groups#show, show),
discussion_topic in assignment_json, page/discussion/quiz date_details
with overrides, `_method` POST overrides (assignment, override, peer
review), trailing-slash routes, edit/new redirect index_edit_params,
turnitin on edit/new, in_closed_grading_period, checkpoint
needs_grading_count on assignment_groups#show.
## Discarded / narrowed
- master_course_status + blueprint child date locks: Gemini port broke
  8 of 14 blueprint_assignments_spec examples; fallbacks restored.
- `assignment_json discussion_topic sub_assignment`: new narrow fallback.
  Calendar sub_assignment events (calendar/assignments_cal.rs, not mine)
  use the plain title, not `title_with_required_replies`; once the
  serializer stopped falling back, calendar_events_api_spec 4969 failed.
## Gates
1. HTTP parity (run.sh, slot 6, HEAD 3b9fa8061ee build): 364+338 reads,
   45 writes, 41 HTML, 788/788 identical. `checkpoints` list order normalized (no ORDER BY).
2. Check suite, external vs rust, 0 failures in both: calendar_events_api
   269, assignment_overrides 89, assignment_groups_api 53, assignments 118,
   assignment_edit 44, da_assignments 21, create_edit_assign_to 22,
   blueprint 14, student 35, submissions_student 36,
   peer_review_override_dates 10, da_observer 5, index_assign_to 20.
   Rerun on HEAD build: groups_api, overrides, da, blueprint all pass.
3. Served (9 rust-mode files): 2488 rust / 334 proxy. Fallbacks for the
   same files 348 (cp5) -> 330. `assignment_json discussion_topic` 31 ->
   21 (all sub_assignment), observer DA 2 -> 0. Top left: classic
   student view 40, complex param 20, master_course_status 8.
4. Negative control: forcing observer DA visibility true fails
   da_assignments_spec :38 and :50; reverted.
## Remaining
Classic student view, complex params, active rubric association on show
(time box spent recovering), master_course_status,
blueprint child date locks, sub_assignment discussion_topic (needs the
calendar title fix by dashboard-calendar).
Commit 3b9fa8061ee. Shared-code commits: none. Start 08:45 UTC, end 12:50 UTC (commit queue took ~1.5h).
