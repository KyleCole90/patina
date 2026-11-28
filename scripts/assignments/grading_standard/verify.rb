# frozen_string_literal: true
# Prints each twin's assignments and its standard's saved columns.
require "json"
fx = JSON.parse(ENV.fetch("GS_FIXTURES"))
res = %w[rails rust].to_h do |side|
  f = fx[side]
  gs = GradingStandard.find(f["standard"])
  rows = Assignment.where(context_id: f["course"]).order(:id).map do |a|
    [a.title, a.grading_type, a.grading_standard_id == gs.id ? "<standard>" : a.grading_standard_id]
  end
  [side, { assignments: rows, usage_count: gs.usage_count, context_code: gs.context_code.sub(/\d+/, "N"),
           touched: gs.updated_at > 1.hour.ago }]
end
puts "GS_STATE=" + JSON.generate(res)
