# frozen_string_literal: true
# Prints each twin's assignments' group categories.
require "json"
fx = JSON.parse(ENV.fetch("GS_FIXTURES"))
res = %w[rails rust].to_h do |side|
  f = fx[side]
  names = { f["gc1"] => "gc1", f["gc2"] => "gc2" }
  [side, Assignment.where(id: [f["open"], f["done"]]).order(:id).map { |a| [a.title, names[a.group_category_id]] }]
end
puts "GS_STATE=" + JSON.generate(res)
