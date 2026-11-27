# Seeds canvas_test_$SLOT for gradebooks#grade_summary anonymous comment author.
require "json"

root = Account.default
tag = SecureRandom.hex(4)

def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  p = root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}")
  [u, p.id]
end

teacher, pt = mk(root, "Tina Teacher", tag)
s1, p1 = mk(root, "Sam Student", tag)
s2, p2 = mk(root, "Sue Peer", tag)

course = root.courses.create!(name: "GSAnon #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

# 1. Anonymous peer reviews assignment with peer comment + teacher comment + own comment
asg_pr = course.assignments.create!(
  title: "AnonPR #{tag}", points_possible: 10, submission_types: "online_text_entry",
  peer_reviews: true, anonymous_peer_reviews: true, workflow_state: "published"
)
sub_pr = asg_pr.submit_homework(s1, submission_type: "online_text_entry", body: "s1 work")
sub_pr.submission_comments.create!(author: s2, comment: "Anonymous peer feedback")
sub_pr.submission_comments.create!(author: teacher, comment: "Teacher feedback visible")
sub_pr.submission_comments.create!(author: s1, comment: "My own comment")

# 2. Regular assignment with explicit anonymous: true comment
asg_anon_c = course.assignments.create!(
  title: "AnonComment #{tag}", points_possible: 10, submission_types: "online_text_entry",
  workflow_state: "published"
)
sub_ac = asg_anon_c.submit_homework(s1, submission_type: "online_text_entry", body: "s1 work 2")
sub_ac.submission_comments.create!(author: s2, comment: "Explicitly anonymous comment", anonymous: true)

puts({
  course: course.id,
  teacher: { id: teacher.id, p: pt },
  s1: { id: s1.id, p: p1 },
  s2: { id: s2.id, p: p2 }
}.to_json)
