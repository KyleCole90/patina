# frozen_string_literal: true
# Twin courses for the web AssignmentGroupsController#create (JSON and HTML):
# each has two groups already, and a student so the create recomputes scores.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "AGW Teacher")
teacher.pseudonyms.create!(unique_id: "agw_t_#{tag}@example.com", account:)
student = User.create!(name: "AGW Student")
student.pseudonyms.create!(unique_id: "agw_s_#{tag}@example.com", account:)
out = { teacher: teacher.pseudonym.id, student: student.pseudonym.id }
%w[rails rust].each do |side|
  course = account.courses.create!(name: "AGW #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  g1 = course.assignment_groups.create!(name: "First")
  g2 = course.assignment_groups.create!(name: "Second")
  out[side] = { course: course.id, g1: g1.id, g2: g2.id }
end
puts "AGW_FIXTURES=" + JSON.generate(out)
