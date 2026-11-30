# frozen_string_literal: true
# Twin courses: API updates that carry assignment[quiz_lti] (dropped by strong params).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "UQL Teacher")
teacher.pseudonyms.create!(unique_id: "uql_t_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "UQL", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  plain = course.assignments.create!(title: "UQL Plain", points_possible: 5, submission_types: "online_text_entry")
  out[side] = { course: course.id, plain: plain.id, group: plain.assignment_group_id, teacher: teacher.pseudonym.id, teacher_user: teacher.id }
end
puts "FIXTURES=" + JSON.generate(out)
