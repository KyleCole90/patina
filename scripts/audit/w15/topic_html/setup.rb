# frozen_string_literal: true
# Twin courses: a REST graded topic create whose message is HTML. Rust used to
# write the topic and assignment, then fall back on the nested assignment's
# description (api_user_content), so Rails created a second pair.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "TH Teacher")
teacher.pseudonyms.create!(unique_id: "th_t_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "TH", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  out[side] = { course: course.id, teacher: teacher.pseudonym.id, group: course.assignment_groups.first_or_create!(name: "Assignments").id }
end
puts "FIXTURES=" + JSON.generate(out)
