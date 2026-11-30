# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
t6 = ->(t) { t&.utc&.iso8601(6) }
state = fx.to_h do |side, ids|
  rows = [ids["asg"], ids["plain"]].map do |aid|
    a = Assignment.find(aid)
    [t6.(a.due_at), t6.(a.unlock_at), t6.(a.lock_at), a.versions.count,
     a.assignment_overrides.order(:id).map { |o| [o.set_type, t6.(o.due_at), t6.(o.lock_at), o.assignment_version, o.versions.count] },
     a.submissions.order(:user_id).map { |s| [s.user.name, t6.(s.cached_due_date), s.workflow_state] }]
  end
  [side, rows]
end
puts state.to_json
puts(state["rails"] == state["rust"] ? "STATE_OK" : "STATE_DIFF")
