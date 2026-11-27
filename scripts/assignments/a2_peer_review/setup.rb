# frozen_string_literal: true
require "json"

account = Account.default
course = Course.create!(name: "A2 Peer Review Parity", account: account)
course.offer!
course.enable_feature!(:assignments_2_student)
ag = course.assignment_groups.create!(name: "Assignments")

teacher = User.create!(name: "A2PR Teacher", short_name: "A2PR Teacher")
teacher.pseudonyms.create!(unique_id: "a2pr_teacher_#{Process.pid}@example.com", account: account)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

s1 = User.create!(name: "A2PR Student 1", short_name: "A2PR S1")
s1.pseudonyms.create!(unique_id: "a2pr_s1_#{Process.pid}@example.com", account: account)
course.enroll_user(s1, "StudentEnrollment", enrollment_state: "active")

s2 = User.create!(name: "A2PR Student 2", short_name: "A2PR S2")
s2.pseudonyms.create!(unique_id: "a2pr_s2_#{Process.pid}@example.com", account: account)
course.enroll_user(s2, "StudentEnrollment", enrollment_state: "active")

outsider = User.create!(name: "A2PR Outsider", short_name: "A2PR Out")
outsider.pseudonyms.create!(unique_id: "a2pr_out_#{Process.pid}@example.com", account: account)

asg = course.assignments.create!(
  title: "Peer Review Essay",
  assignment_group: ag,
  points_possible: 10,
  submission_types: "online_text_entry",
  peer_reviews: true,
  workflow_state: "published",
)
asg.submit_homework(s1, submission_type: "online_text_entry", body: "S1 essay")
asg.submit_homework(s2, submission_type: "online_text_entry", body: "S2 essay")
asg.assign_peer_review(s1, s2)

asg_anon = course.assignments.create!(
  title: "Anon Peer Review Essay",
  assignment_group: ag,
  points_possible: 10,
  submission_types: "online_text_entry",
  peer_reviews: true,
  anonymous_peer_reviews: true,
  workflow_state: "published",
)
asg_anon.submit_homework(s1, submission_type: "online_text_entry", body: "S1 anon")
sub2_anon = asg_anon.submit_homework(s2, submission_type: "online_text_entry", body: "S2 anon")
asg_anon.assign_peer_review(s1, s2)

mod = course.context_modules.create!(name: "Module 1")
asg_mod = course.assignments.create!(
  title: "Module Item Essay",
  assignment_group: ag,
  points_possible: 10,
  submission_types: "online_text_entry",
  workflow_state: "published",
)
tag = mod.add_item(type: "assignment", id: asg_mod.id)

fixtures = {
  course_id: course.id,
  asg_id: asg.id,
  asg_anon_id: asg_anon.id,
  anon_asset_id: sub2_anon.anonymous_id,
  asg_mod_id: asg_mod.id,
  mod_item_id: tag.id,
  s2_id: s2.id,
  student1: s1.pseudonym.id,
  outsider: outsider.pseudonym.id,
}
puts "A2PR_FIXTURES=#{fixtures.to_json}"
