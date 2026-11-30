# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.to_h do |side, ids|
  c = Course.find(ids["course"])
  tool_name = ->(t) { t.content&.name }
  rows = c.assignments.order(:id).map do |a|
    t = ContentTag.where(context: a).order(:id).first
    [a.title, a.submission_types, a.peer_reviews, a.workflow_state, a.points_possible,
     t && [t.title, t.url, t.new_tab, t.content_type, tool_name.call(t), t.workflow_state, t.comments, t.tag_type, t.context_code&.sub(/\d+/, "N"), !t.root_account_id.nil?]]
  end
  [side, rows]
end
puts state.to_json
puts(state["rails"] == state["rust"] ? "STATE_OK" : "STATE_DIFF")
