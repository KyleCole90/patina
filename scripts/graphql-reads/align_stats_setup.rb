# frozen_string_literal: true

# Gate 1 fixture for GetCourseAlignmentStatsQuery: a course with two outcomes,
# one aligned to an assignment and to a rubric; a teacher, a student, an outsider.
require "json"

root = Account.default
root.enable_feature!(:improved_outcomes_management)
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 AS #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_as_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
_o, op = mk.call("Outsider")
course = Course.create!(name: "W12 AS #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
o1 = course.created_learning_outcomes.create!(title: "O1")
o2 = course.created_learning_outcomes.create!(title: "O2")
course.root_outcome_group.add_outcome(o1)
course.root_outcome_group.add_outcome(o2)
a = course.assignments.create!(title: "aligned", points_possible: 10)
course.assignments.create!(title: "plain", points_possible: 10)
o1.align(a, course)
rubric = outcome_with_rubric = course.rubrics.create!(title: "R", context: course, data: [{ id: "c1", description: "x", points: 3, learning_outcome_id: o1.id, ratings: [{ id: "r1", description: "y", points: 3 }] }])
o1.align(rubric, course)
m = course.context_modules.create!(name: "Align module")
m.add_item(type: "assignment", id: a.id)
File.write(ARGV[0], JSON.generate({ course_id: course.id, group_id: course.root_outcome_group.id, teacher_pid: tp.id, student_pid: sp.id, outsider_pid: op.id }))
