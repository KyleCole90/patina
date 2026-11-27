# frozen_string_literal: true
require "json"

account = Account.default
account.enable_feature!(:peer_review_allocation_and_grading)
account.settings[:allow_assign_to_differentiation_tags] = { value: true }
account.save!

course = Course.create!(name: "Peer Review CRUD Parity", account: account)
course.offer!
course.enable_feature!(:peer_review_allocation_and_grading)
ag = course.assignment_groups.create!(name: "Assignments")
section = course.course_sections.create!(name: "PR Section A")

teacher = User.create!(name: "PR Teacher", short_name: "PR Teacher")
teacher.pseudonyms.create!(unique_id: "pr_teacher_#{Process.pid}@example.com", account: account)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")

student = User.create!(name: "PR Student", short_name: "PR Student")
student.pseudonyms.create!(unique_id: "pr_student_#{Process.pid}@example.com", account: account)
course.enroll_user(student, "StudentEnrollment", enrollment_state: "active")

group_cat = course.group_categories.create!(name: "PR Groups")
diff_cat = course.group_categories.create!(name: "PR Diff Tags", non_collaborative: true)
diff_tag = course.groups.create!(name: "PR Tag 1", group_category: diff_cat)
diff_tag.add_user(student)

make_pr_asg = lambda do |label|
  asg = course.assignments.create!(
    title: "PR Existing #{label}",
    assignment_group: ag,
    points_possible: 20,
    submission_types: "online_text_entry",
    workflow_state: "published",
    peer_reviews: true,
    peer_review_count: 2,
    due_at: Time.utc(2026, 3, 1, 23, 59, 59),
    unlock_at: Time.utc(2026, 2, 1, 0, 0, 0),
    lock_at: Time.utc(2026, 3, 20, 23, 59, 59),
  )
  ov_sec = asg.assignment_overrides.create!(
    set: section,
    due_at_overridden: true,
    due_at: Time.utc(2026, 3, 5, 23, 59, 59),
    unlock_at_overridden: true,
    unlock_at: Time.utc(2026, 2, 5, 0, 0, 0),
    lock_at_overridden: true,
    lock_at: Time.utc(2026, 3, 25, 23, 59, 59),
  )
  ov_tag = asg.assignment_overrides.create!(
    set: diff_tag,
    due_at_overridden: true,
    due_at: Time.utc(2026, 3, 6, 23, 59, 59),
  )
  pr_sub = PeerReview::PeerReviewCreatorService.call(
    parent_assignment: asg,
    points_possible: 10,
    grading_type: "points",
    due_at: Time.utc(2026, 3, 10, 23, 59, 59),
  )
  PeerReview::DateOverriderService.call(
    peer_review_sub_assignment: pr_sub,
    overrides: [
      { course_section_id: section.id, due_at: "2026-03-15T23:59:59Z" },
      { group_id: diff_tag.id, due_at: "2026-03-16T23:59:59Z" },
    ],
    reload_associations: true,
  )
  pr_ov_sec = pr_sub.assignment_overrides.active.find_by!(parent_override_id: ov_sec.id)
  pr_ov_tag = pr_sub.assignment_overrides.active.find_by!(parent_override_id: ov_tag.id)
  {
    asg_id: asg.id,
    ov_sec_id: ov_sec.id,
    ov_tag_id: ov_tag.id,
    pr_ov_sec_id: pr_ov_sec.id,
    pr_ov_tag_id: pr_ov_tag.id,
  }
end

rails_pair = make_pr_asg.call("Rails")
rust_pair = make_pr_asg.call("Rust")

fixtures = {
  course_id: course.id,
  ag_id: ag.id,
  section_id: section.id,
  group_cat_id: group_cat.id,
  diff_tag_id: diff_tag.id,
  student_id: student.id,
  rails: rails_pair,
  rust: rust_pair,
  teacher: teacher.pseudonym.id,
  student: student.pseudonym.id,
}
puts "PR_FIXTURES=#{fixtures.to_json}"
