# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.to_h do |side, ids|
  course = Course.find(ids["course"])
  rows = AssetUserAccess.where(context: course).order(:asset_code, :user_id).map do |a|
    [a.asset_code.sub(/\d+$/) { |n| ids.key(n.to_i) || n }, a.asset_group_code.to_s.sub(/\d+$/) { |n| ids.key(n.to_i) || n },
     a.asset_category, a.membership_type, a.display_name.to_s.sub(/ (rails|rust)$/, ""), a.view_score.to_f, a.user_id == ids["teacher_user"] ? "t" : "s"]
  end
  progs = ContextModuleProgression.where(context_module_id: ids["mod"]).map { |p| [p.workflow_state, p.requirements_met.to_a.size] }
  [side, { rows:, progs: }]
end
puts JSON.pretty_generate(state)
puts(state["rails"] == state["rust"] ? "STATE_OK" : "STATE_DIFF")
