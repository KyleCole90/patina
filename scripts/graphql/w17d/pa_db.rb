# frozen_string_literal: true
require "json"
s = JSON.parse(ENV.fetch("W17D_SETUP"))
rows = %w[rails rust].map { |side| Progress.where(context_type: "Course", context_id: s[side]["course"]).count }
puts(rows[0] == rows[1] ? "DB SAME progresses #{rows[0]}" : "DB DIFF progresses #{rows.inspect}")
