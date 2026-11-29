# Seeds canvas_test_$SLOT: rubric peer reviews on assignments with a peer review sub assignment.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, _tp = mk(root, "Pr Teacher", tag)
s1, p1 = mk(root, "Pr One", tag)
s2, p2 = mk(root, "Pr Two", tag)
s3, p3 = mk(root, "Pr Three", tag)
course = root.courses.create!(name: "PR #{tag}", workflow_state: "available")
course.enable_feature!(:peer_review_allocation_and_grading)
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
def world(course, suffix, s1, s2, s3, count)
  a = course.assignments.create!(title: "PR #{suffix}", points_possible: 10, submission_types: "online_text_entry",
                                 peer_reviews: true, peer_review_count: count, workflow_state: "published")
  a.create_peer_review_sub_assignment!(peer_reviews: true, points_possible: 5, peer_review_count: count)
  [s1, s2, s3].each { |s| a.submit_homework(s, submission_type: "online_text_entry", body: "#{s.name} work") }
  r = course.rubrics.create!(title: "R #{suffix}", points_possible: 10,
                             data: [{ id: "c1", description: "Quality", points: 10, ratings: [{ id: "r1", description: "Good", points: 10 }, { id: "r2", description: "Bad", points: 0 }] }])
  ra = r.associate_with(a, course, purpose: "grading", use_for_grading: false)
  a.assign_peer_review(s1, s2)
  a.assign_peer_review(s1, s3)
  a.assign_peer_review(s2, s3)
  { a: a.id, pr: a.peer_review_sub_assignment.id, ra: ra.id, ar_pr: AssessmentRequest.where(assessor: s1).last.peer_review_sub_assignment_id }
end
puts({ course: course.id, s1: s1.id, s2: s2.id, s3: s3.id, p1:, p2:, p3:,
       rails: world(course, "R", s1, s2, s3, 2), rust: world(course, "U", s1, s2, s3, 2),
       rails1: world(course, "R1", s1, s2, s3, 1), rust1: world(course, "U1", s1, s2, s3, 1) }.to_json)
