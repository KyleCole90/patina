# Seeds canvas_test_$SLOT: moderated assignments with provisional grades, one world per server.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
mod, pm = mk(root, "Pg Moderator", tag)
gr, pg = mk(root, "Pg Grader", tag)
st, ps = mk(root, "Pg Student", tag)
course = root.courses.create!(name: "PG #{tag}", workflow_state: "available")
course.enroll_teacher(mod, enrollment_state: "active")
course.enroll_teacher(gr, enrollment_state: "active")
course.enroll_student(st, enrollment_state: "active")
def world(course, s, mod, gr, st)
  a = course.assignments.create!(title: "PG #{s}", points_possible: 10, moderated_grading: true, grader_count: 2,
                                 final_grader: mod, submission_types: "online_text_entry", workflow_state: "published")
  a.submit_homework(st, submission_type: "online_text_entry", body: "x")
  sub = a.submissions.find_by(user: st)
  g1 = sub.find_or_create_provisional_grade!(gr, score: 7)
  g2 = sub.find_or_create_provisional_grade!(mod, score: 9)
  { a: a.id, g1: g1.id, g2: g2.id, sub: sub.id }
end
puts({ course: course.id, pm:, pg:, ps:, rails: world(course, "R", mod, gr, st), rust: world(course, "U", mod, gr, st) }.to_json)
