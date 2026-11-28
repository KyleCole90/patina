# frozen_string_literal: true
# Prints each twin's assignments' post_to_sis.
require "json"
fx = JSON.parse(ENV.fetch("CTZ_FIXTURES"))
res = %w[rails rust].to_h do |side|
  rows = Assignment.where(context_id: fx["tz_#{side}"]["course"]).order(:id).map do |a|
    [a.title, a.post_to_sis, a.grading_type, a.submission_types]
  end
  [side, rows]
end
puts "CTZ_STATE=" + JSON.generate({ "tz" => res })
