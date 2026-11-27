# frozen_string_literal: true
# dump enrollment state rows for the given course ids as JSON lines
ids = ARGV[0].split(",").map(&:to_i)
t0 = Time.parse(ARGV[1])
ids.each do |cid|
  c = Course.find(cid)
  rows = c.enrollments.order(:id).map do |e|
    es = EnrollmentState.find_by(enrollment_id: e.id)
    { type: e.type, wf: e.workflow_state, state: es&.state, cur: es&.state_is_current, acc: es&.access_is_current,
      restricted: es&.restricted_access, lock: es&.lock_version,
      started: es&.state_started_at&.iso8601, until: es&.state_valid_until&.iso8601,
      user_touched: e.user.updated_at > t0 }
  end
  puts({ course: cid, start_at: c.start_at&.iso8601, conclude_at: c.conclude_at&.iso8601,
         restrict: c.restrict_enrollments_to_course_dates, rows: }.to_json)
end
