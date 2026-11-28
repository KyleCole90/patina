# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("DST_FIXTURES"))
res = %w[rails rust].to_h do |side|
  f = fx[side]
  asgs = Assignment.where(context_id: f["course"]).order(:id).map { |a| [a.title, a.workflow_state] }
  groups = AssignmentGroup.where(context_id: f["course"]).order(:id).map { |g| [g.name, g.workflow_state] }
  subs = Submission.where(assignment_id: [f["submitted"], f["web_one"]]).order(:id).map { |s| [s.workflow_state, s.submission_type] }
  progs = ContextModuleProgression.joins(:context_module).where(context_modules: { context_id: f["course"] }).pluck(:current)
  [side, { asgs:, groups:, subs:, progs: }]
end
puts "DST_STATE=" + JSON.generate(res)
