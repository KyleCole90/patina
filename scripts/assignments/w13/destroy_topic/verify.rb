# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.transform_values do |ids|
  a = Assignment.find(ids["asg"])
  t = DiscussionTopic.find(ids["topic"])
  { "asg" => [a.workflow_state, a.versions.count, a.updated_at > 2.minutes.ago],
    "topic" => [t.workflow_state, t.deleted_at.present?, t.updated_at > 2.minutes.ago],
    "stream" => StreamItem.where(asset_type: "DiscussionTopic", asset_id: ids["topic"]).count,
    "subs" => Submission.where(assignment_id: ids["asg"]).pluck(:workflow_state),
    "progress" => Progress.where(context_type: "Course", context_id: ids["course"]).pluck(:tag, :workflow_state).sort,
    "scores" => Score.where(enrollment_id: Enrollment.where(course_id: ids["course"]).select(:id)).order(:id).map { |sc| [sc.current_score, sc.final_score] } }
end
if state["rails"] == state["rust"]
  puts "STATE_OK #{state["rails"].to_json[0, 300]}"
else
  puts "STATE_DIFF rails=#{state["rails"].to_json}\n rust=#{state["rust"].to_json}"
end
