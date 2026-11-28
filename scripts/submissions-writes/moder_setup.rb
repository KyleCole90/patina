# Seeds canvas_test_$SLOT like speedgrader_moderated_grading_spec: a moderated
# assignment (grader_count 1) with a provisional grade and comment, one twin
# course per server, graded by a teacher and by a TA.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
out = { root: root.id }
%w[a b].each do |side|
  %w[teacher ta].each do |role|
    grader, gp = mk(root, "#{role} #{side}", tag)
    student, = mk(root, "stu #{role} #{side}", tag)
    course = root.courses.create!(name: "MOD #{role} #{side} #{tag}", workflow_state: "available")
    (role == "teacher") ? course.enroll_teacher(grader, enrollment_state: "active") : course.enroll_ta(grader, enrollment_state: "active")
    course.enroll_student(student, enrollment_state: "active")
    a = course.assignments.create!(name: "moderated", points_possible: 10, moderated_grading: true, grader_count: 1)
    sub = a.submit_homework(student, body: "hi")
    sub.find_or_create_provisional_grade!(grader, score: 7)
    sub.add_comment(commenter: grader, comment: "wat", provisional: true)
    out["#{role}_#{side}"] = { course: course.id, a: a.id, u: student.id, p: gp }
  end
end
puts out.to_json
