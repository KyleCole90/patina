# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.transform_values do |ids|
  a = Assignment.find(ids["plain"])
  [a.title, a.points_possible, a.submission_types, a.external_tool_tag.present?, a.versions.count]
end
puts(state["rails"] == state["rust"] ? "STATE_OK #{state["rails"].to_json}" : "STATE_DIFF rails=#{state["rails"].to_json} rust=#{state["rust"].to_json}")
