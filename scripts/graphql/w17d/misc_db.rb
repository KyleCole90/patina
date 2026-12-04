# frozen_string_literal: true
require "json"
s = JSON.parse(ENV.fetch("W17D_SETUP"))
s["rails"].each_key do |k|
  a, b = %w[rails rust].map { |side| u = User.find(s[side][k]["uid"]); [u.read_attribute_before_type_cast(:preferences), u.updated_at > u.created_at] }
  puts "#{(a == b) ? "DB SAME" : "DB DIFF"} prefs #{k}: #{a.inspect}#{(a == b) ? "" : " vs #{b.inspect}"}"
end
