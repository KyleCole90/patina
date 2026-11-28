# frozen_string_literal: true
# Twin fixtures for Wave 11 CreateStudentSubmissionComment (peer review).
require "json"

tag = "w11prc_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
root.enable_feature!(:peer_review_allocation_and_grading)
root.enable_feature!(:assignments_2_student)

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("student1")
  s2, s2p = mk.call("student2")
  s3, s3p = mk.call("student3")
  outsider, op = mk.call("outsider")

  course = root.courses.create!(name: "PRC #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(s1, enrollment_state: "active")
  course.enroll_student(s2, enrollment_state: "active")
  course.enroll_student(s3, enrollment_state: "active")

  # Assignment 1: peer review without rubric, peer_review_count=2 (so 1st review completes AR without submitting sub_assignment)
  a1 = course.assignments.create!(
    name: "PR No Rubric #{side}",
    workflow_state: "published",
    peer_reviews: true,
    automatic_peer_reviews: false,
    peer_review_count: 2,
    points_possible: 10,
    submission_types: "online_text_entry"
  )
  sub1 = a1.submit_homework(s1, body: "s1 work", submission_type: "online_text_entry")
  sub2 = a1.submit_homework(s2, body: "s2 work", submission_type: "online_text_entry")
  sub3 = a1.submit_homework(s3, body: "s3 work", submission_type: "online_text_entry")
  a1.create_peer_review_sub_assignment!(peer_reviews: true, peer_review_count: 2)
  ar12 = a1.assign_peer_review(s1, s2)
  ar13 = a1.assign_peer_review(s1, s3)

  # Assignment 2: anonymous peer reviews without rubric (no sub_assignment)
  a2 = course.assignments.create!(
    name: "PR Anon #{side}",
    workflow_state: "published",
    peer_reviews: true,
    anonymous_peer_reviews: true,
    points_possible: 10,
    submission_types: "online_text_entry"
  )
  a2_sub1 = a2.submit_homework(s1, body: "s1 anon", submission_type: "online_text_entry")
  a2_sub2 = a2.submit_homework(s2, body: "s2 anon", submission_type: "online_text_entry")
  ar_anon = a2.assign_peer_review(s1, s2)

  # Assignment 3: peer review WITH active rubric (comment should NOT complete AR)
  a3 = course.assignments.create!(
    name: "PR With Rubric #{side}",
    workflow_state: "published",
    peer_reviews: true,
    points_possible: 10,
    submission_types: "online_text_entry"
  )
  rubric = course.rubrics.create!(title: "R #{side}", points_possible: 10)
  RubricAssociation.create!(rubric: rubric, association_object: a3, context: course, purpose: "grading", workflow_state: "active")
  a3_sub1 = a3.submit_homework(s1, body: "s1 rub", submission_type: "online_text_entry")
  a3_sub2 = a3.submit_homework(s2, body: "s2 rub", submission_type: "online_text_entry")
  ar_rub = a3.assign_peer_review(s1, s2)

  {
    "s1_pid" => s1p.id, "s1_id" => s1.id,
    "s2_pid" => s2p.id, "s2_id" => s2.id,
    "s3_pid" => s3p.id, "s3_id" => s3.id,
    "outsider_pid" => op.id,
    "sub1_id" => sub1.id, "sub2_id" => sub2.id, "sub3_id" => sub3.id,
    "ar12_id" => ar12.id, "ar13_id" => ar13.id,
    "a2_sub1_id" => a2_sub1.id, "a2_sub2_id" => a2_sub2.id, "ar_anon_id" => ar_anon.id,
    "a3_sub1_id" => a3_sub1.id, "a3_sub2_id" => a3_sub2.id, "ar_rub_id" => ar_rub.id
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
