# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.transform_values do |ids|
  %w[a b c].map { |k| AssignmentOverride.where(assignment_id: ids[k]).pluck(:set_type, :set_id, :title, :workflow_state) }
end
puts(state["rails"] == state["rust"] ? "STATE_OK #{state["rails"].to_json}" : "STATE_DIFF rails=#{state["rails"].to_json} rust=#{state["rust"].to_json}")
