# frozen_string_literal: true
require_relative "../common_verify"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.to_h do |side, ids|
  ovs = AssignmentOverride.where(assignment_id: ids["asg"]).order(:id).to_a
  names = ids.to_h { |k, v| [v, "<#{k}>"] }
  ovs.each_with_index { |o, i| names[o.id] ||= "<ov#{i}>" }
  [side, { count: ovs.size, states: ovs.map(&:workflow_state),
           versions: ovs.map { |o| o.versions.order(:number).map { |v| [v.number, norm_version(v.yaml, names)] } } }]
end
%w[parsed raw].each do |kind|
  pick = ->(s) { s.transform_values { |x| [x[:count], x[:states], x[:versions].map { |vs| vs.map { |n, h| [n, h[kind.to_sym]] } }] } }
  puts "#{kind.upcase}_#{pick.call(state)["rails"] == pick.call(state)["rust"] ? "SAME" : "DIFF"}"
end
puts JSON.pretty_generate(state) unless state["rails"] == state["rust"]
puts(state.transform_values { |x| [x[:count], x[:states], x[:versions].map { |vs| vs.map { |n, h| [n, h[:parsed]] } }] }.values.uniq.size == 1 ? "STATE_OK" : "STATE_DIFF")
