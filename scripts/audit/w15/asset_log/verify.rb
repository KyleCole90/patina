# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.to_h do |side, ids|
  course = Course.find(ids["course"])
  rows = AssetUserAccess.where(context: course).order(:asset_code).map do |a|
    [a.asset_code.sub(/\d+$/) { |n| ids.key(n.to_i) || n }, a.asset_category, a.view_score.to_f]
  end
  [side, rows]
end
puts state.to_json
puts(state["rails"] == state["rust"] ? "STATE_OK" : "STATE_DIFF")
