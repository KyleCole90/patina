# frozen_string_literal: true

# Gate 1 fixture for StudentContextCard, shaped like people_spec and
# analytics_2/student_context_tray_spec: account admin, teacher, graded student.
require "json"

root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 SCC #{name}")
  p = u.pseudonyms.create!(unique_id: "w12_scc_#{name.downcase}_#{tag}", account: root)
  [u, p]
end
admin, ap = mk.call("Admin")
root.account_users.create!(user: admin)
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
_outsider, op = mk.call("Outsider")
course = Course.create!(name: "W12 SCC #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
e = course.enroll_student(student, enrollment_state: "active")
e.update!(last_activity_at: 1.day.ago.change(usec: 0))
a = course.assignments.create!(title: "SCC A1", points_possible: 10, submission_types: "online_text_entry")
a.submit_homework(student, submission_type: "online_text_entry", body: "x")
a.grade_student(student, grade: "7", grader: teacher)
b = course.assignments.create!(title: "SCC A2", points_possible: 5)
b.grade_student(student, excuse: true, grader: teacher)

File.write(ARGV[0], JSON.pretty_generate({
  course_id: course.id, student_id: student.id, admin_pid: ap.id,
  teacher_pid: tp.id, student_pid: sp.id, outsider_pid: op.id
}))
