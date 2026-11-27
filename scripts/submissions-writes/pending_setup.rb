# Seeds canvas_test_$SLOT for files#create_pending intent parity.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tp = mk(root, "Tess Teacher", tag)
s1, p1 = mk(root, "Sam One", tag)
_o, po = mk(root, "Otto Outsider", tag)
course = root.courses.create!(name: "PEND #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
up = course.assignments.create!(title: "upload", points_possible: 10, submission_types: "online_upload", workflow_state: "published")
txt = course.assignments.create!(title: "text", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
gd = DiscussionTopic.create_graded_topic!(course:, title: "graded")
locked = root.courses.create!(name: "PEND2 #{tag}", workflow_state: "available")
locked.enroll_student(s1, enrollment_state: "active")
locked.update!(allow_student_forum_attachments: false)
puts({ root: root.id, course: course.id, locked: locked.id, up: up.id, txt: txt.id, gd: gd.assignment_id, s1: s1.id,
       teacher: tp, t1: p1, out: po, tid: teacher.id, oid: _o.id }.to_json)
