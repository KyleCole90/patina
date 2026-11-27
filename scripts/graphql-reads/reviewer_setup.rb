# frozen_string_literal: true

# Gate 1 fixture for GetStudentAssignment(WithReviewerSubmission): two students
# peer review each other on a rubric-graded assignment (peer_review_rubrics_spec).
require "json"

root = Account.default
tag = "#{Time.now.to_i}_#{rand(99_999)}"
mk = lambda do |name|
  u = User.create!(name: "W12 PR #{name}")
  [u, u.pseudonyms.create!(unique_id: "w12_pr_#{name.downcase}_#{tag}", account: root)]
end
teacher, tp = mk.call("Teacher")
s1, p1 = mk.call("Student1")
s2, = mk.call("Student2")
s3, p3 = mk.call("Student3")
course = Course.create!(name: "W12 PR #{tag}", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
a = course.assignments.create!(title: "PR assignment", points_possible: 30, submission_types: "online_text_entry",
                               peer_reviews: true, automatic_peer_reviews: false, description: "<p>Review it</p>")
a.assign_peer_review(s1, s2)
a.assign_peer_review(s2, s1)
rubric = course.rubrics.create!(title: "Rubric 1", user: teacher, context: course, points_possible: 10,
                                data: [{ id: "c1", description: "Crit", long_description: "Long", points: 10,
                                         ratings: [{ id: "r1", description: "Full", long_description: "", points: 10 },
                                                   { id: "r2", description: "None", long_description: "", points: 0 }] }])
rubric.associate_with(a, course, purpose: "grading")
a.submit_homework(s1, body: "student 1 submission")
a.submit_homework(s2, body: "student 2 <b>submission</b>")
sub = ->(u) { a.submissions.find_by(user: u).id }
File.write(ARGV[0], JSON.generate({ assignment_id: a.id, s1_pid: p1.id, s3_pid: p3.id,
                                    s1_sub: sub.call(s1), s2_sub: sub.call(s2), s3_sub: sub.call(s3) }))
