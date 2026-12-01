# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
Notification.where("name LIKE 'W15 Audit Probe%'").delete_all
state = fx.to_h do |side, ids|
  topic = DiscussionTopic.find(ids["topic"])
  sub = Submission.find_by(assignment_id: ids["asg"], user: topic.discussion_entries.first&.user)
  [side, { entries: topic.discussion_entries.pluck(:message), submission: sub&.workflow_state, submission_type: sub&.submission_type }]
end
puts state.to_json
puts(state["rails"] == state["rust"] ? "STATE_OK" : "STATE_DIFF")
