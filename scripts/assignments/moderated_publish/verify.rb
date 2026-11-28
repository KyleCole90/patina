# frozen_string_literal: true
# Prints each twin's moderated assignment state and its students' submissions.
require "json"
fx = JSON.parse(ENV.fetch("GS_FIXTURES"))
res = %w[rails rust].to_h do |side|
  a = Assignment.find(fx[side]["asg"])
  [side, { workflow_state: a.workflow_state, moderated: a.moderated_grading, grader_count: a.grader_count,
           submissions: a.submissions.order(:id).map { |s| [s.workflow_state, s.cached_due_date] } }]
end
puts "GS_STATE=" + JSON.generate(res)
