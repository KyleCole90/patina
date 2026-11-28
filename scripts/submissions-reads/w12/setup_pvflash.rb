# Seeds canvas_test_$SLOT: a differentiated assignment the student is no
# longer assigned (override destroyed) with an existing submission, for the
# preview's flash.now notice. Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Stu One", tag)
course = root.courses.create!(name: "PVF #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
a = course.assignments.create!(title: "DA", only_visible_to_overrides: true, submission_types: "online_text_entry", points_possible: 5)
o = a.assignment_overrides.create!(set: course.default_section)
a.submit_homework(s1, submission_type: "online_text_entry", body: "mine")
o.destroy
a2 = course.assignments.create!(title: "visible", submission_types: "online_text_entry", points_possible: 5)
a2.submit_homework(s1, submission_type: "online_text_entry", body: "ok")
puts({ course: course.id, a: a.id, a2: a2.id, s1: s1.id, teacher: tt, t1: }.to_json)
