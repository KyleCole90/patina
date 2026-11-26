# Seeds canvas_test_$SLOT for assignment_groups include[]=submission_comments
# and read_state (K-5 grades). Prints one JSON line of ids/tokens.
require "json"

root = Account.default
tag = SecureRandom.hex(4)

def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}")
  [u, u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token]
end

teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Sam One", tag)
s2, t2 = mk(root, "Sue Two", tag)
s3, t3 = mk(root, "Sid Three", tag)
obs, to = mk(root, "Olive Observer", tag)
_out, tx = mk(root, "Otto Outsider", tag)
course = root.courses.create!(name: "Groups #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)
course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s2.id)

g1 = course.assignment_groups.create!(name: "Homework")
g2 = course.assignment_groups.create!(name: "Empty")
a1 = course.assignments.create!(title: "Graded", assignment_group: g1, points_possible: 10,
                                submission_types: "online_text_entry", workflow_state: "published")
a2 = course.assignments.create!(title: "Commented", assignment_group: g1, points_possible: 5,
                                submission_types: "online_text_entry", workflow_state: "published")
a3 = course.assignments.create!(title: "Nothing", assignment_group: g1, points_possible: 5,
                                workflow_state: "published")
a1.submit_homework(s1, body: "my essay")
a1.grade_student(s1, grade: 8, grader: teacher)
a1.submission_for_student(s1).add_comment(author: teacher, comment: "nice <b>work</b>")
a1.submission_for_student(s1).add_comment(author: s1, comment: "thanks")
a2.submission_for_student(s2).add_comment(author: teacher, comment: "where is it?")
a2.submission_for_student(s1).add_comment(author: teacher, comment: "draft", draft_comment: true)
a1.grade_student(s3, grade: 3, grader: teacher)

puts({ course: course.id, g2: g2.id, users: [s1.id, s2.id, s3.id, obs.id],
       teacher: tt, t1:, t2:, t3:, to:, tx: }.to_json)
