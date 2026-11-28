# Seeds canvas_test_$SLOT: students with SIS ids for
# students/submissions?student_ids[]=sis_user_id:... Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag, sis = nil)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  p = root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}", sis_user_id: sis)
  [u, p.id, p.unique_id]
end
teacher, tt, = mk(root, "Tess Teacher", tag)
s1, t1, l1 = mk(root, "Stu One", tag, "sis-one-#{tag}")
s2, = mk(root, "Stu Two", tag, "sis-two-#{tag}")
course = root.courses.create!(name: "SIS #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
a = course.assignments.create!(title: "A", points_possible: 5, submission_types: "online_text_entry")
a.submit_homework(s1, submission_type: "online_text_entry", body: "x")
puts({ course: course.id, a: a.id, s1: s1.id, s2: s2.id, sis1: "sis-one-#{tag}", sis2: "sis-two-#{tag}",
       login1: l1, teacher: tt, t1: }.to_json)
