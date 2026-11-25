# frozen_string_literal: true
# Seeds deterministic fixtures in slot 4 DB for graphql-grading HTTP parity tests.

require "json"

tag = "gql_grading_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
root.save! if root.new_record?
Account.site_admin

def make_user_and_pseudonym(root, name, email)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user_and_pseudonym(root, "Grading Teacher", "#{tag}_teacher@example.com")
student1, student1_p = make_user_and_pseudonym(root, "Grading Student One", "#{tag}_student1@example.com")
student2, student2_p = make_user_and_pseudonym(root, "Grading Student Two", "#{tag}_student2@example.com")
observer, observer_p = make_user_and_pseudonym(root, "Grading Observer", "#{tag}_observer@example.com")
outsider, outsider_p = make_user_and_pseudonym(root, "Grading Outsider", "#{tag}_outsider@example.com")

course = root.courses.create!(name: "GraphQL Grading Parity Course", workflow_state: "available")
sec_a = course.course_sections.create!(name: "Section A")
sec_b = course.course_sections.create!(name: "Section B")

course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student1, enrollment_state: "active", section: sec_a)
course.enroll_student(student2, enrollment_state: "active", section: sec_b)
obs_enr = course.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", associated_user_id: student1.id)
obs_enr.update!(associated_user_id: student1.id) if obs_enr.associated_user_id.nil?

ag1 = course.assignment_groups.create!(name: "Homework", position: 1, group_weight: 40.0, rules_hash: { "drop_lowest" => 1 })
ag2 = course.assignment_groups.create!(name: "Exams", position: 2, group_weight: 60.0)

a1 = course.assignments.create!(
  title: "Essay One",
  assignment_group: ag1,
  points_possible: 100.0,
  submission_types: "online_text_entry,online_upload",
  due_at: Time.utc(2026, 12, 1, 23, 59, 0),
  workflow_state: "published",
  position: 1
)
a2 = course.assignments.create!(
  title: "Exam One",
  assignment_group: ag2,
  points_possible: 50.0,
  submission_types: "online_text_entry",
  due_at: Time.utc(2026, 12, 15, 23, 59, 0),
  workflow_state: "published",
  position: 1
)
a3_unpub = course.assignments.create!(
  title: "Draft Assignment",
  assignment_group: ag1,
  points_possible: 25.0,
  submission_types: "online_text_entry",
  workflow_state: "unpublished",
  position: 2
)

sub1 = a1.submit_homework(student1, body: "<p>Student one essay</p>")
a1.grade_student(student1, score: 92, grader: teacher)
sub1.add_comment(author: teacher, comment: "Nice work on essay one")
sub1.add_comment(author: student1, comment: "Thank you!")
sub1.reload

sub2 = a2.find_or_create_submission(student1)

# Learning outcome in course root outcome group
lo = LearningOutcome.create!(
  context: course,
  short_description: "Critical Thinking",
  description: "Analyze arguments carefully",
  calculation_method: "highest"
)
course.root_outcome_group.add_outcome(lo)

# Peer review course with peer_review_allocation_and_grading enabled
pr_course = root.courses.create!(name: "GraphQL Peer Review Course", workflow_state: "available")
pr_course.enable_feature!(:peer_review_allocation_and_grading)
pr_course.enroll_teacher(teacher, enrollment_state: "active")
pr_course.enroll_student(student1, enrollment_state: "active")
pr_course.enroll_student(student2, enrollment_state: "active")

pr_asgn = pr_course.assignments.create!(
  title: "Peer Review Essay",
  points_possible: 50.0,
  submission_types: "online_text_entry",
  workflow_state: "published",
  peer_reviews: true,
  peer_review_count: 1,
  anonymous_peer_reviews: false,
  peer_review_submission_required: true,
  peer_review_across_sections: true
)
pr_sub_asgn = PeerReviewSubAssignment.create!(
  parent_assignment: pr_asgn,
  context: pr_course,
  assignment_group: pr_asgn.assignment_group,
  title: "Peer Review Essay - Peer Reviews",
  points_possible: 10.0,
  grading_type: "points",
  submission_types: "peer_review",
  workflow_state: "published"
)
pr_sub1 = pr_asgn.submit_homework(student1, body: "<p>PR essay one</p>")
pr_sub2 = pr_asgn.submit_homework(student2, body: "<p>PR essay two</p>")
ar1 = pr_asgn.assign_peer_review(student1, student2)

# Rubric + rubric assessment on peer review assignment
rubric = Rubric.create!(
  context: pr_course,
  title: "Peer Review Rubric",
  points_possible: 10.0,
  data: [
    {
      id: "crit_1",
      description: "Clarity",
      long_description: "Writing is clear",
      points: 10.0,
      criterion_use_range: false,
      ratings: [
        { id: "rat_1", description: "Full", long_description: "Great", points: 10.0 },
        { id: "rat_2", description: "None", long_description: "Missing", points: 0.0 }
      ]
    }
  ]
)
ra_assoc = rubric.associate_with(pr_asgn, pr_course, purpose: "grading", use_for_grading: true)
rubric_assessment = ra_assoc.assess(
  user: student2,
  assessor: student1,
  artifact: pr_sub2,
  assessment: {
    assessment_type: "peer_review",
    criterion_crit_1: { points: 10.0, rating_id: "rat_1", comments: "Very clear!" }
  }
)
ar1.update!(rubric_assessment:) if ar1

rule1 = AllocationRule.create!(
  course: pr_course,
  assignment: pr_asgn,
  assessor: student1,
  assessee: student2,
  must_review: true,
  review_permitted: true,
  applies_to_assessor: true,
  workflow_state: "active"
)

# ScheduledPost on a1
pp1 = PostPolicy.find_or_create_by!(assignment: a1, course: course) { |p| p.post_manually = true }
sp1 = ScheduledPost.create!(
  assignment: a1,
  post_policy: pp1,
  root_account_id: root.id,
  post_grades_at: Time.utc(2026, 12, 20, 12, 0, 0),
  post_comments_at: Time.utc(2026, 12, 20, 12, 0, 0)
)

# CommentBankItems for teacher
CommentBankItem.create!(user: teacher, course: course, comment: "Great thesis statement")
CommentBankItem.create!(user: teacher, course: course, comment: "Please cite sources")

# Account admin for AccountGradingStatusQuery
admin, admin_p = make_user_and_pseudonym(root, "Grading Admin", "#{tag}_admin@example.com")
root.account_users.create!(user: admin)

# Unpublished course for auth checks
unpub_course = root.courses.create!(name: "Unpublished Grading Course", workflow_state: "created")
unpub_course.enroll_teacher(teacher, enrollment_state: "active")
unpub_course.enroll_student(student1, enrollment_state: "active")

puts JSON.pretty_generate(
  root_account_id: root.id,
  admin_id: admin.id,
  admin_pseudonym_id: admin_p.id,
  teacher_id: teacher.id,
  teacher_pseudonym_id: teacher_p.id,
  student1_id: student1.id,
  student1_pseudonym_id: student1_p.id,
  student2_id: student2.id,
  student2_pseudonym_id: student2_p.id,
  observer_id: observer.id,
  observer_pseudonym_id: observer_p.id,
  outsider_id: outsider.id,
  outsider_pseudonym_id: outsider_p.id,
  course_id: course.id,
  unpub_course_id: unpub_course.id,
  pr_course_id: pr_course.id,
  assignment1_id: a1.id,
  assignment2_id: a2.id,
  assignment3_unpub_id: a3_unpub.id,
  pr_assignment_id: pr_asgn.id,
  pr_sub_assignment_id: pr_sub_asgn.id,
  allocation_rule_id: rule1.id,
  submission1_id: sub1.id,
  submission2_id: sub2.id,
  pr_sub1_id: pr_sub1.id,
  pr_sub2_id: pr_sub2.id,
  scheduled_post_id: sp1.id,
  rubric_assessment_id: rubric_assessment&.id
)
