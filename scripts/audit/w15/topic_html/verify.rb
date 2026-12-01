# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.to_h do |side, ids|
  c = Course.find(ids["course"])
  [side, { topics: c.discussion_topics.pluck(:title), assignments: c.assignments.pluck(:title, :description),
           asg_versions: c.assignments.map { |a| a.versions.count } }]
end
puts state.to_json
puts(state["rails"] == state["rust"] ? "STATE_OK" : "STATE_DIFF")
