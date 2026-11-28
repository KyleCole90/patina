# Seeds canvas_test_$SLOT: submissions#show requests that end in
# render_unauthorized_action (another student's submission; an invited
# teacher in an unpublished course). Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Stu One", tag)
s2, t2 = mk(root, "Stu Two", tag)
course = root.courses.create!(name: "UA #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
a = course.assignments.create!(title: "A", points_possible: 5, submission_types: "online_text_entry")
a.submit_homework(s1, submission_type: "online_text_entry", body: "x")
t3u, t3 = mk(root, "Ivy Invited", tag)
c2 = root.courses.create!(name: "UA2 #{tag}")
c2.enroll_teacher(t3u)
s3, = mk(root, "Stu Three", tag)
c2.enroll_student(s3, enrollment_state: "active")
a2 = c2.assignments.create!(title: "B", points_possible: 5, submission_types: "online_text_entry")
puts({ course: course.id, a: a.id, s1: s1.id, c2: c2.id, a2: a2.id, s3: s3.id, teacher: tt, t1:, t2:, t3: }.to_json)
