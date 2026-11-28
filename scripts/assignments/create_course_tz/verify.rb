# frozen_string_literal: true
# Prints each twin's assignments' dates.
require "json"
fx = JSON.parse(ENV.fetch("CTZ_FIXTURES"))
res = %w[rails rust].to_h do |side|
  rows = Assignment.where(context_id: fx["tz_#{side}"]["course"]).order(:id).map do |a|
    [a.title, a.due_at&.utc&.iso8601, a.lock_at&.utc&.iso8601, a.all_day, a.all_day_date&.iso8601, a.time_zone_edited]
  end
  [side, rows]
end
puts "CTZ_STATE=" + JSON.generate({ "tz" => res })
