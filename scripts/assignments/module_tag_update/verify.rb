# frozen_string_literal: true
# Prints the DB state the module-tag writes touch, for both twin courses.
require "json"
fx = JSON.parse(ENV.fetch("MTU_FIXTURES"))
res = %w[rails rust].to_h do |side|
  f = fx[side]
  tags = ContentTag.where(content_type: "Assignment", content_id: [f["asg"], f["plain"]]).order(:id).map { |t| [t.title, t.workflow_state] }
  mod = ContextModule.find(f["module"])
  progs = ContextModuleProgression.where(context_module_id: f["module"]).pluck(:current)
  asg = Assignment.find(f["asg"])
  [side, { tags:, module_touched: mod.updated_at > 1.hour.ago, progressions_current: progs, title: asg.title, workflow: asg.workflow_state }]
end
puts "MTU_STATE=" + JSON.generate(res)
