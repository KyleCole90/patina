# frozen_string_literal: true
require "json"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.transform_values do |ids|
  Assignment.where(context_id: ids["course"]).order(:id).map do |a|
    a.attributes.slice("title", "settings", "hide_in_gradebook", "omit_from_final_grade", "submission_types", "workflow_state", "points_possible",
                       "peer_reviews", "anonymous_peer_reviews", "position", "post_to_sis")
     .merge("tag" => a.external_tool_tag&.attributes&.slice("url", "content_type", "title", "new_tab"))
  end
end
if state["rails"] == state["rust"]
  puts "STATE_OK #{state["rails"].to_json[0, 400]}"
else
  puts "STATE_DIFF rails=#{state["rails"].to_json}\n rust=#{state["rust"].to_json}"
end
