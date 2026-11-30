# frozen_string_literal: true
recent = 10.minutes.ago
puts({
  states: EnrollmentState.joins(:enrollment).order("enrollments.type").map { |s| s.attributes.slice("state", "state_is_current", "lock_version", "state_started_at", "state_valid_until", "restricted_access", "access_is_current").merge("type" => s.enrollment.type) },
  course_touched: Course.order(:id).map { |c| c.updated_at > recent },
  users_touched: User.order(:id).map { |u| [u.name, u.updated_at > recent] },
  term: EnrollmentTerm.order(:id).map { |t| t.attributes.slice("name", "start_at", "end_at") },
  overrides: EnrollmentDatesOverride.order(:id).map { |o| o.attributes.slice("enrollment_type", "start_at", "end_at") },
  jobs: Delayed::Job.order(:id).map(&:tag),
}.to_json)
