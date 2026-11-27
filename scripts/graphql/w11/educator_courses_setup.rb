# frozen_string_literal: true
# Fixtures for GetEducatorCourses Gate 1 parity test.
require "json"

tag = "w10ec_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default

mk = lambda do |n|
  u = User.create!(name: n, short_name: n, sortable_name: n)
  [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}@example.com", account: root)]
end
teacher, tp = mk.call("teacher")
student, sp = mk.call("student")
outsider, op = mk.call("outsider")

term = root.enrollment_terms.create!(name: "Fall #{tag}")
c1 = root.courses.create!(name: "Zebra Biology", course_code: "BIO101", sis_source_id: "SIS-BIO-#{tag}", enrollment_term: term, workflow_state: "available")
c2 = root.courses.create!(name: "Alpha Chem", course_code: "CHM201", sis_source_id: "SIS-CHM-#{tag}", workflow_state: "available")
c3 = root.courses.create!(name: "Deleted Course", workflow_state: "deleted")
c1.enroll_teacher(teacher, enrollment_state: "active")
c2.enroll_teacher(teacher, enrollment_state: "invited")
c3.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_student(student, enrollment_state: "active")

puts JSON.generate("teacher_pid" => tp.id, "student_pid" => sp.id, "outsider_pid" => op.id)
