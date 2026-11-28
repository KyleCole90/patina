# frozen_string_literal: true
t0 = Time.parse(ARGV[1])
ARGV[0].split(",").map(&:to_i).each do |cid|
  c = Course.find(cid)
  rows = c.all_enrollments.order(:id).map do |e|
    es = e.enrollment_state
    { type: e.type, wf: e.workflow_state, completed_at: !e.completed_at.nil?, touched: e.updated_at >= t0,
      user_touched: e.user.updated_at >= t0, state: es.state, cur: es.state_is_current, acc: es.access_is_current,
      restricted: es.restricted_access, lock: es.lock_version }
  end
  puts({ course: cid, wf: c.workflow_state, rows: }.to_json)
end
