# Seeds canvas_test_$SLOT: students with no submission row (as
# create_users_in_course leaves them), for submissions_api#show's
# Submission.new path. Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Blue One", tag)
s2, t2 = mk(root, "Blue Two", tag)
course = root.courses.create!(name: "NS #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
a = course.assignments.create!(title: "filtering assignment", submission_types: "online_text_entry",
                               grading_type: "points", points_possible: 10, due_at: 1.day.ago)
a2 = course.assignments.create!(title: "no due", submission_types: "online_text_entry", points_possible: 5)
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
Submission.where(assignment_id: [a.id, a2.id]).delete_all
puts({ course: course.id, a: a.id, a2: a2.id, s1: s1.id, s2: s2.id, teacher: tt, t1:, t2: }.to_json)
