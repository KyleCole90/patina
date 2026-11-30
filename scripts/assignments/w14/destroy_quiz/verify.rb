# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.to_h do |side, ids|
  q = Quizzes::Quiz.find(ids["quiz"]); a = Assignment.find(ids["asg"])
  [side, { quiz: [q.workflow_state, !q.deleted_at.nil?, q.assignment_id == a.id], asg: a.workflow_state,
           asg_versions: a.versions.count, quiz2: Quizzes::Quiz.find(ids["quiz2"]).workflow_state,
           tags: ContentTag.where(content: q).pluck(:workflow_state) }]
end
puts state.to_json
puts(state["rails"] == state["rust"] ? "STATE_OK" : "STATE_DIFF")
