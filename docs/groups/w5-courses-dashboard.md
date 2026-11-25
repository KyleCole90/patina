# Wave 5: courses-dashboard (slot 12)

Gemini start time not recorded; its run hit a quota error ~2h20m into the 3h box. Opus took over 22:01 UTC, end 00:45 UTC.
Gemini's committed work: 670acb4ac7b (user tabs), 7844c96f4cb (K5 observer). Its ~4.5k uncommitted lines in
my files compiled; Opus verified them in both modes and committed them unchanged, then fixed one security issue.

## Commits
- 1d36f7072f2 dashboard: activity stream items, planner submittables/bookmarks/account contexts, todo items, dashboard query params
- c9e4359e192 courses: wiki and empty classic modules home views, `POST /courses/:id` (`_method=put`), mixed `course[event]` + fields, course activity_stream/todo via dashboard renderers
- CSRF fix, committed with this report (random pad for masked tokens in `new_course_form` and classic modules home; was a zero pad that exposed the raw token)
- No shared-code commits.

## Requests moved (Gate 3, cp4 before -> after, same spec files)
Spec files: stream_items_api, todo_items_api, courses_api, context_modules_teacher_homepage, dashboard_sidebar, student_planner, courses_original.
- `activity_stream non-empty stream_item_json` 35 -> 0; `courses#show non-feed home view` 30 -> 2
- `course update mixed event and fields` 21 -> 0 (now reach `course update complex field`, 20 -> 39: net 0)
- `planner quizzes, peer_reviews, or sub_assignments` 16 -> 0 (6 now `planner peer_reviews in range`); `planner assignment with submittable` 12 -> 0
- `course todo_items with published assignments` 12 -> 0; `dashboard_sidebar observed_user_id` 4 -> 0
- All my fallback reasons on these files: 272 -> 214 (after count includes a partial duplicate courses_api run, so it overstates).

## Gates (build of HEAD 1e092fdfa31 + CSRF fix)
- table_tests: ok.
- 1 HTTP parity: courses 165/165 identical (115 reads, 34 writes, 16 HTML); dashboard 191/191 (156 reads, 28 writes, 7 HTML).
- 2 Check suite, external vs rust: identical failure sets. stream_items 39/0 both; todo_items 6 fail both (same ids);
  courses_api 16 fail both (same ids); teacher_homepage 13/0; dashboard_sidebar 9/0; courses_original 27/0;
  student_planner 46/0 external, rust once 1 failure (`:327 deletes a To Do`), which passed alone and on a full rerun (46/0): order flake.
- 4 Negative control: `render_activity_stream` forced to `[]` -> stream_items_api 30 of 39 fail; reverted.

## Still fallback
- `course update complex field` (39), `courses#create callbacks and template copy` (20), `courses#show non-empty classic modules` (20): module item rendering not ported.
- `activity_stream api_user_content` (13) and `submission item` (4): content rewriting and submission stream JSON.
- `planner peer_reviews in range` (6), `planner horizon or restrict_quantitative_data course` (4).
- Unregistered `/courses/:id/settings` (124) and the widget/educator dashboard target: not started (no time after the takeover).

## Security note
The automated review also flagged planner context checks using the target user's rights; that matches Rails
`set_params` (`context.grants_any_right?(@user, ...)`, observer course skip), so it is unchanged.
