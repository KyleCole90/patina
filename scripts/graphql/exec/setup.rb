# frozen_string_literal: true
# graphql-exec gate 1 fixtures: a course with a teacher, a student, an outsider
# and one of each thing the known documents read.
require "json"
root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "GX #{name}")
  [u, u.pseudonyms.create!(unique_id: "gx_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
student, sp = mk.call("Student")
outsider, op = mk.call("Outsider")
course = Course.create!(name: "GX #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
group = course.assignment_groups.create!(name: "gx group")
a = course.assignments.create!(title: "gx", assignment_group: group, points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
sub = a.submit_homework(student, body: "hi")
topic = course.discussion_topics.create!(title: "gx topic", message: "m", user: teacher)
mod = course.context_modules.create!(name: "gx module")
mod.add_item(type: "assignment", id: a.id)
course.wiki_pages.create!(title: "gx page", body: "b")
cat = course.group_categories.create!(name: "gx set")
g = course.groups.create!(name: "gx g", group_category: cat)
g.add_user(student)
File.write(ARGV[0], JSON.generate({ teacher_pid: tp.id, student_pid: sp.id, outsider_pid: op.id, root: root.id,
                                    teacher_id: teacher.id, student_id: student.id, course: course.id, assignment: a.id,
                                    submission: sub.id, topic: topic.id, module: mod.id, group: g.id }))
