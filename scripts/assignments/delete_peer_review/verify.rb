# frozen_string_literal: true
# Prints each twin's remaining assessment requests.
require "json"
fx = JSON.parse(ENV.fetch("DPR_FIXTURES"))
res = %w[rails rust].to_h do |side|
  f = fx[side]
  rows = AssessmentRequest.where(id: [f["r1"], f["r2"]]).order(:id).map { |r| [r.id == f["r1"] ? "r1" : "r2", r.workflow_state] }
  [side, rows]
end
puts "DPR_STATE=" + JSON.generate(res)
