# frozen_string_literal: true
# Gate 1 fixtures for PostAssignmentGrades errors: one course per side.
require "json"
tag = "w17pa_#{Time.now.to_i}_#{rand(100_000)}"
mk = lambda do |name|
  u = User.create!(name: "#{tag} #{name}")
  p = u.pseudonyms.create!(unique_id: "#{tag}_#{name}@example.com", account: Account.default)
  [u, p]
end
out = {}
%w[rails rust].each do |side|
  teacher, tp = mk.call("teacher_#{side}")
  student, sp = mk.call("student_#{side}")
  course = Course.create!(name: "#{tag} #{side}", account: Account.default, workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  a = course.assignments.create!(title: "#{tag} a", points_possible: 5, workflow_state: "published")
  m = course.assignments.create!(title: "#{tag} m", points_possible: 5, workflow_state: "published", moderated_grading: true, grader_count: 1, final_grader: teacher)
  out[side] = { "course" => course.id, "teacher_pid" => tp.id, "student_pid" => sp.id, "a" => a.id, "m" => m.id }
end
_, op = mk.call("outsider")
out["outsider_pid"] = op.id
puts JSON.generate(out)
