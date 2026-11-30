# frozen_string_literal: true
# Twin courses; POST graded anonymous topics (Rails' @errors[:anonymous_state]).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "AG Teacher")
teacher.pseudonyms.create!(unique_id: "ag_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "AG Student")
student.pseudonyms.create!(unique_id: "ag_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "AG", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  gc = course.group_categories.create!(name: "GC")
  out[side] = { course: course.id, teacher: teacher.pseudonym.id, student: student.pseudonym.id, gc: gc.id,
                group: course.assignment_groups.create!(name: "G").id }
end
puts "FIXTURES=" + JSON.generate(out)
