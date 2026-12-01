# frozen_string_literal: true
# Prints category_display_name / category_description for every category
# Notification#category_display_name names, as JSON (en).
require "json"
cats = File.read("app/models/notification.rb").scan(/^\s+when (.+)$/).flatten.flat_map { |l| l.scan(/"([^"]+)"/).flatten }.uniq
out = cats.to_h do |c|
  n = Notification.new(category: c, name: "x")
  [c, { "display" => n.category_display_name, "description" => n.category_description }]
end
puts JSON.generate(out)
