# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.transform_values do |ids|
  g = AssignmentGroup.find(ids["group"])
  { "group" => [g.group_weight, g.rules, g.updated_at > 2.minutes.ago],
    "scores" => Score.where(enrollment_id: Enrollment.where(course_id: ids["course"]).select(:id)).order(:id).map { |s| [s.current_score, s.final_score, s.assignment_group_id.present?] } }
end
puts(state["rails"] == state["rust"] ? "STATE_OK #{state["rails"].to_json}" : "STATE_DIFF rails=#{state["rails"].to_json} rust=#{state["rust"].to_json}")
