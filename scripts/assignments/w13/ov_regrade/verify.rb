# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.transform_values do |ids|
  { "scores" => Enrollment.where(course_id: ids["course"], type: "StudentEnrollment").order(:user_id).map { |e| [e.computed_current_score, e.computed_final_score] },
    "subs" => Submission.where(assignment_id: ids["asg"]).order(:user_id).map { |s| [s.workflow_state, s.cached_due_date.present?] },
    "students" => AssignmentOverrideStudent.where(assignment_override_id: ids["ov"]).active.count }
end
puts(state["rails"] == state["rust"] ? "STATE_OK #{state["rails"].to_json}" : "STATE_DIFF rails=#{state["rails"].to_json} rust=#{state["rust"].to_json}")
