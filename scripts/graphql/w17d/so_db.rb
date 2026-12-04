# frozen_string_literal: true
require "json"
s = JSON.parse(ENV.fetch("W17D_SETUP"))
rows = %w[rails rust].map do |side|
  e = Enrollment.find(s[side]["enrollment"])
  [e.scores.order(:id).map { |x| [x.course_score, x.override_score, x.workflow_state] },
   Auditors::ActiveRecord::GradeChangeRecord.where(context_id: s[side]["course"]).count]
end
puts(rows[0] == rows[1] ? "DB SAME #{rows[0].inspect}" : "DB DIFF #{rows.inspect}")
