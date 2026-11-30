# frozen_string_literal: true
# Twin courses: override creates whose only set key is noop_id (null, "1", "abc").
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "NOP Teacher")
teacher.pseudonyms.create!(unique_id: "nop_t_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "NOP", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  ids = { course: course.id, teacher: teacher.pseudonym.id }
  %w[a b c].each { |k| ids[k.to_sym] = course.assignments.create!(title: "NOP #{k}", points_possible: 5).id }
  out[side] = ids
end
puts "FIXTURES=" + JSON.generate(out)
