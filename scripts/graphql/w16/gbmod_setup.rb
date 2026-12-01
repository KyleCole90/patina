# frozen_string_literal: true
# Wave 16 gate 1 for the gradebook submission queries on an unpublished
# moderated assignment: provisional grades rewrite submission rows, so heap
# order differs from id order (srgb_anonymous_moderated_spec).
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W16 GBM #{name}")
  [u, u.pseudonyms.create!(unique_id: "w16_gbm_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
students = (1..4).map { |i| mk.call("S#{i}") }
course = Course.create!(name: "W16 GBM #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
students.each { |s, _| course.enroll_student(s, enrollment_state: "active") }
plain = course.assignments.create!(title: "plain", points_possible: 10)
mod = course.assignments.create!(title: "moderated", points_possible: 10, moderated_grading: true, grader_count: 1,
                                 final_grader: teacher, anonymous_grading: true)
students.each { |s, _| mod.submit_homework(s, body: "x") }
plain.grade_student(students[0][0], grade: "7", grader: teacher)
[students[2], students[0]].each { |s, _| mod.grade_student(s, grade: "5", grader: teacher, provisional: true) }
File.write(ARGV[0], JSON.generate({ course_id: course.id, teacher_pid: tp.id, s1_id: students[0][0].id,
                                    s1_pid: students[0][1].id, s3_id: students[2][0].id }))
