# frozen_string_literal: true

# w31 graphql-audit-b fixtures, run after w30/seed.rb: an observer, a
# peer-reviewed assignment, grading statuses, comment bank items and an
# outcome subgroup. Merges the new ids into the JSON at ARGV[0].
require "json"
ids = JSON.parse(File.read(ARGV[0]))
root = Account.find(ids["root"])
course = Course.find(ids["course"])
teacher = User.find(ids["teacher_id"])
student = User.find(ids["student_id"])
student2 = User.find(ids["student2_id"])
tag = ids["tag"]

observer = User.create!(name: "W31 Observer", sortable_name: "Observer, W31")
op = observer.pseudonyms.create!(unique_id: "w31_observer_#{tag}", account: root)
course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student.id)
ta = User.create!(name: "W31 TA", sortable_name: "TA, W31")
tap = ta.pseudonyms.create!(unique_id: "w31_ta_#{tag}", account: root)
course.enroll_ta(ta, enrollment_state: "active")
enrollment = student.enrollments.find_by(course:)

pr = course.assignments.create!(title: "w31 peer reviewed", points_possible: 10, submission_types: "online_text_entry",
                                workflow_state: "published", peer_reviews: true, peer_review_count: 1,
                                due_at: Time.zone.parse("2026-12-10T12:00:00Z"))
s1 = pr.submit_homework(student, body: "pr one")
s2 = pr.submit_homework(student2, body: "pr two")
req = pr.assign_peer_review(student2, student)
pr.assign_peer_review(student, student2)
rule = AllocationRule.create!(course:, assignment: pr, assessor: student, assessee: student2, must_review: true)

cgs = CustomGradeStatus.create!(name: "w31 status", color: "#00ff00", root_account: root, created_by: teacher)
sgs = StandardGradeStatus.create!(status_name: "late", color: "#ff0000", root_account: root)
cbi = CommentBankItem.create!(course:, user: teacher, comment: "w31 bank comment")
CommentBankItem.create!(course:, user: teacher, comment: "w31 second comment")

sub_group = course.root_outcome_group.child_outcome_groups.create!(title: "w31 subgroup", context: course)
o2 = course.created_learning_outcomes.create!(title: "w31 sub outcome", short_description: "w31 sub outcome")
link = sub_group.add_outcome(o2)
acct_group = root.root_outcome_group.child_outcome_groups.create!(title: "w31 account group", context: root)
o3 = root.created_learning_outcomes.create!(title: "w31 account outcome", short_description: "w31 account outcome")
acct_group.add_outcome(o3)

File.write(ARGV[0], JSON.generate(ids.merge(
  observer_pid: op.id, enrollment: enrollment.id, observer_id: observer.id, ta_pid: tap.id, ta_id: ta.id,
  pr_assignment: pr.id, pr_sub1: s1.id, pr_sub2: s2.id, assessment_request: req.id, allocation_rule: rule.id,
  custom_status: cgs.id, standard_status: sgs.id, comment_bank_item: cbi.id,
  outcome_group: course.root_outcome_group.id, sub_group: sub_group.id, outcome2: o2.id, outcome_link: link.id,
  account_group: root.root_outcome_group.id, account_sub_group: acct_group.id, outcome3: o3.id
)))
