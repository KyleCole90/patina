# frozen_string_literal: true
# graphql-b gate 1 fixtures: a course with a teacher, a student and an outsider.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W16B #{name}")
  [u, u.pseudonyms.create!(unique_id: "w16b_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
outsider, op = mk.call("Outsider")
course = Course.create!(name: "W16B #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
teacher.comment_bank_items.create!(course:, comment: "nice")
a = course.assignments.create!(title: "w16b")
File.write(ARGV[0], JSON.generate({ teacher_pid: tp.id, student_pid: sp.id, outsider_pid: op.id,
                                    teacher_id: teacher.id, student_id: student.id, course: course.id, assignment: a.id }))
