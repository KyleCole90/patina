# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.transform_values do |ids|
  %w[mod plain unmuted].to_h do |k|
    a = Assignment.find(ids[k])
    [k, { "muted" => a.muted, "touched" => a.updated_at > 2.minutes.ago, "versions" => a.versions.count,
          "version_yaml_keys" => a.versions.current&.yaml&.then { |y| YAML.unsafe_load(y).keys },
          "policy" => a.post_policy&.post_manually,
          "subs" => a.submissions.order(:user_id).map { |s| [s.posted_at.present?, s.score, s.workflow_state] },
          "group_touched" => a.assignment_group.updated_at > 2.minutes.ago }]
  end.merge("course_touched" => Course.find(ids["course"]).updated_at > 2.minutes.ago,
            "scores" => Score.where(enrollment_id: Enrollment.where(course_id: ids["course"]).select(:id)).order(:id).map { |sc| [sc.current_score, sc.final_score, sc.unposted_current_score] })
end
if state["rails"] == state["rust"]
  puts "STATE_OK #{state["rails"].to_json[0, 300]}"
else
  puts "STATE_DIFF rails=#{state["rails"].to_json}\n rust=#{state["rust"].to_json}"
end
