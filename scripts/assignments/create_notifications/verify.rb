# frozen_string_literal: true
# Prints each twin course's assignments and the messages sent about them.
require "json"
fx = JSON.parse(ENV.fetch("ACN_FIXTURES"))
res = fx.select { |k, _| k.end_with?("_rails", "_rust") }.transform_values do |f|
  ids = Assignment.where(context_id: f["course"]).order(:id).pluck(:id)
  { assignments: Assignment.where(id: ids).order(:id).map { |a| [a.title, a.workflow_state] },
    messages: Message.where(context_type: "Assignment", context_id: ids).count,
    stream_items: StreamItem.where(asset_type: "Assignment", asset_id: ids).count }
end
pairs = res.keys.map { |k| k.sub(/_(rails|rust)\z/, "") }.uniq.to_h { |b| [b, { "rails" => res["#{b}_rails"], "rust" => res["#{b}_rust"] }] }
puts "ACN_STATE=" + JSON.generate(pairs)
