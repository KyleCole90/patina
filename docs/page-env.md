# Shared page JavaScript environment helpers (`crates/web/src/page`)

HTML page handlers built on `page::Shell`, `page::CourseShell`, and `page::AccountShell` (see `rust/docs/page-shell.md`) can populate Canvas's controller `ENV` helpers, `INST.editorButtons`, `@padless`, and the Student View button without duplicating Rails logic.

## Modules

- **`page::rce`** (`rce_js_env_base`, `insert_rce_js_env`, `external_tools_display_hashes`, `editor_buttons`)
  - `insert_rce_js_env(&mut env, &RceInputs { .. })`: emits `RICH_CONTENT_APP_HOST`, `JWT` (omitted when anonymous), `RICH_CONTENT_CAN_UPLOAD_FILES`, `RICH_CONTENT_CAN_EDIT_FILES`, `RICH_CONTENT_FILES_TAB_DISABLED` (for courses), and `RICH_CONTENT_INST_RECORD_TAB_DISABLED` (inherited via `accounts.settings[:disable_rce_media_uploads]`).
  - `external_tools_display_hashes(pool, base_url, placement, context, account_ids, custom_settings, can_right)`: ports `ApplicationController#external_tools_display_hashes` for `wiki_page_menu`, `wiki_index_menu`, `assignment_menu`, `assignment_index_menu`, `assignment_group_menu`, `discussion_topic_menu`, `quiz_menu`, `student_context_card`, etc.
  - `editor_buttons(...)`: ports `ApplicationHelper#editor_buttons` / `ContextExternalTool.editor_button_json`. `CourseShell::page` and `AccountShell::page` populate `Page.editor_buttons` automatically whenever active `editor_button` tools exist.
- **`page::env_helpers`**
  - `insert_context_action_source(&mut env, ContextActionSource::Assignments | Syllabus | Submissions | DiscussionTopic | SpeedGrader | Quizzes)`: sets `ENV.CONTEXT_ACTION_SOURCE`.
  - `insert_conditional_release_service_env(&mut env, &course_env, &account_chain)`: ports `js_env(ConditionalRelease::Service.env_for(@context))` (always sets `CONDITIONAL_RELEASE_SERVICE_ENABLED`).
  - `insert_conditional_release_js_env(&mut env, pool, &course_env, &account_chain, has_user, &opts)`: ports `ApplicationController#conditional_release_js_env` (no-op when disabled; sets `CONDITIONAL_RELEASE_SERVICE_ENABLED` and `CONDITIONAL_RELEASE_ENV` including optional `active_rules`).
  - `insert_tutorial_js_env(&mut env, pool, &fenv, &shell, is_course, can_manage)`: sets `NEW_USER_TUTORIALS` and `NEW_USER_TUTORIALS_ENABLED_AT_ACCOUNT`.
  - `course_date_range_json(&course_env)` (`VALID_DATE_RANGE`), `section_list_json(&sections, include_name)` (`SECTION_LIST`), `insert_js_rights(&mut env, "WIKI_RIGHTS", &[...])`, `insert_student_context_cards_js_env(...)`, `account_inherited_bool(...)`, `course_inherited_bool(...)`, and `render_mark_as_done(...)` (`MarkDonePresenter`).
- **`page::wiki_env`**
  - `insert_js_wiki_data(&mut env, &WikiDataInputs { .. })`: ports `ApplicationController#set_js_wiki_data` (used by `WikiPagesController` and `CoursesController#show` with `course_home: true`).
  - `insert_wiki_pages_js_env(&mut env, &WikiPagesEnvInputs { .. }, can_right)`: ports `WikiPagesController#wiki_pages_js_env` and `set_block_content_editor_ai_alt_text_js_env`.
- **`Page` layout additions** (backwards-compatible `Default` fields):
  - `padless: true` emits `padless-content` in `<body class="...">`.
  - `student_view_button: Some(format!("/courses/{cid}/student_view/1"))` renders the mobile and desktop "View as Student" buttons.
  - `CourseShell::load` sets `observer_picker` automatically for observer enrollments and lifts the first-visit student badge count fallback when the student has 0 submissions in the course.

## Reference implementation

See `crates/web/src/routes/pages/html.rs` (`wiki_pages#index`, `#show`, `#front_page`, `#edit`, `#revisions`) and `rust/scripts/page-env/http_diff.sh`.
