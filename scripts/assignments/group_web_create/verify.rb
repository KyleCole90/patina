# frozen_string_literal: true
# Prints each twin's assignment groups in position order.
require "json"
fx = JSON.parse(ENV.fetch("AGW_FIXTURES"))
res = %w[rails rust].to_h do |side|
  c = Course.find(fx[side]["course"])
  [side, c.assignment_groups.order(:position, :id).map { |g| [g.name, g.position, g.workflow_state, g.group_weight, g.default_assignment_name] }]
end
puts "AGW_STATE=" + JSON.generate(res)
