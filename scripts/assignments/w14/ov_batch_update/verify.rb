# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.transform_values do |ids|
  %w[a1 a2 a3 b1 b2 c1].to_h do |k|
    o = AssignmentOverride.find(ids[k])
    [k, o.attributes.slice("title", "due_at", "due_at_overridden", "unlock_at", "unlock_at_overridden", "lock_at", "lock_at_overridden",
                          "all_day", "all_day_date", "workflow_state", "unassign_item").merge("assignment_touched" => o.assignment.updated_at > 2.minutes.ago)]
  end.merge("jobs" => Delayed::Job.where("handler LIKE ?", "%#{ids["a"]}%").count,
            "subs" => Submission.where(assignment_id: [ids["a"], ids["b"]]).order(:assignment_id).map { |su| [su.cached_due_date, su.workflow_state, su.score] },
            "scores" => Score.where(enrollment_id: Enrollment.where(course_id: ids["course"]).select(:id)).order(:id).map { |sc| [sc.current_score, sc.final_score, sc.course_score] })
end
if state["rails"] == state["rust"]
  puts "STATE_OK #{state["rails"].to_json[0, 300]}"
else
  puts "STATE_DIFF rails=#{state["rails"].to_json}\n rust=#{state["rust"].to_json}"
end
