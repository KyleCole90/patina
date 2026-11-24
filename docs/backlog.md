# Shared backlog (parent-owned)

Cross-cutting gaps found during waves that belong to the shared request
layer, not to one group. Each needs one owner in a wave.

- **Enrollment recent activity** (found 2026-11-24, wave 3). Rails'
  `ApplicationController` `after_action :update_enrollment_last_activity_at`
  runs `Enrollment::RecentActivity#record_for_access` on every non-4xx/5xx
  response in a course context with a context enrollment: it updates
  `enrollments.last_activity_at` and `total_activity_time` for all the user's
  enrollments in the course, throttled by a Setting threshold. No Rust route
  does this, so DB state drifts from Rails on every Rust-served course
  request. Parity scripts that call Rails first see it as a
  `last_activity_at` diff. Port once in the shared layer (an after-response
  hook keyed off `Ctx`'s context enrollment) with a differential test.
- **Remaining job-blocked fallbacks**: listed in rust/docs/groups/jobs-ruby.md;
  owners can now lift them with `canvas_jobs::ruby`.
- **`lib/api_scope_mapper.rb`**: regenerated 2026-11-23 11:09 differs from
  what the check suite was captured with; 3 scopes_api examples fail on Rails.
- **Pre-commit clean-build guard**: three HEAD breaks in wave 3 came from
  commits that compiled only with uncommitted files.
