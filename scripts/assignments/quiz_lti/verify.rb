# frozen_string_literal: true
# Prints the tag rows and types of assignments the quiz_lti writes created, per twin.
require "json"
fx = JSON.parse(ENV.fetch("QLT_FIXTURES"))
res = fx.select { |k, _| k.end_with?("_rails", "_rust") }.transform_values do |f|
  Assignment.where(context_id: f["course"]).order(:id).map do |a|
    t = a.external_tool_tag
    [a.title, a.submission_types, a.workflow_state, a.peer_reviews, a.quiz_lti?, a.peer_review_submission_required, a.peer_review_across_sections,
     t && t.attributes.slice("content_type", "url", "title", "tag_type", "comments", "workflow_state", "new_tab", "context_code").merge("tool" => t.content&.tool_id)]
  end
end
pairs = res.keys.map { |k| k.sub(/_(rails|rust)\z/, "") }.uniq.to_h do |base|
  [base, { "rails" => res["#{base}_rails"].map { |r| r.to_json.gsub(/assignment_\d+/, "assignment_N") }, "rust" => res["#{base}_rust"].map { |r| r.to_json.gsub(/assignment_\d+/, "assignment_N") } }]
end
puts "QLT_STATE=" + JSON.generate(pairs)
