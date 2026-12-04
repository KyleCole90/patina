# frozen_string_literal: true
# Gate 1 fixtures for SetOverrideScore "not found": one course per side.
require "json"
tag = "w17so_#{Time.now.to_i}_#{rand(100_000)}"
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
  e = course.enroll_student(student, enrollment_state: "active")
  e.scores.first_or_create!(course_score: true)
  out[side] = { "course" => course.id, "teacher_pid" => tp.id, "student_pid" => sp.id, "enrollment" => e.id,
                "teacher_enrollment" => teacher.enrollments.first.id }
end
_, op = mk.call("outsider")
out["outsider_pid"] = op.id
puts JSON.generate(out)
