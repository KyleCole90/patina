# frozen_string_literal: true
# Seeds twin isolated courses for write-parity testing of the `assignments` route group,
# plus extra wiki pages, ungraded discussions, and quizzes on the read world so every
# `learning_object_dates#show` and `assignment_overrides` path has live fixtures.
require "json"

account = Account.default

def ensure_pseudonym(user, account)
  user.pseudonyms.active.find_by(account:) || user.pseudonyms.create!(
    account:,
    unique_id: "asg_parity_#{user.id}_#{rand(100_000)}@example.com",
    password: "password123",
    password_confirmation: "password123"
  )
end

def build_twin(account, label)
  course = account.courses.create!(name: "Asg Write Parity #{label}", workflow_state: "available")
  teacher = User.create!(name: "Teacher #{label}")
  t_pseudo = ensure_pseudonym(teacher, account)
  course.enroll_teacher(teacher, enrollment_state: "active")

  # A second twin course WITH students (for extensions + adhoc overrides).
  course_s = account.courses.create!(name: "Asg Write Parity Students #{label}", workflow_state: "available")
  course_s.enroll_teacher(teacher, enrollment_state: "active")
  student1 = User.create!(name: "Student1 #{label}")
  s1_pseudo = ensure_pseudonym(student1, account)
  student2 = User.create!(name: "Student2 #{label}")
  ensure_pseudonym(student2, account)
  course_s.enroll_student(student1, enrollment_state: "active")
  course_s.enroll_student(student2, enrollment_state: "active")

  # Empty course (no students) fixtures:
  g1 = course.assignment_groups.create!(name: "Group One", position: 1, group_weight: 40)
  g2 = course.assignment_groups.create!(name: "Group Two", position: 2, group_weight: 60)
  g_empty = course.assignment_groups.create!(name: "Group Empty", position: 3, group_weight: 0)
  g_move_src = course.assignment_groups.create!(name: "Group Move Src", position: 4, group_weight: 0)
  a_move = course.assignments.create!(title: "Moved Asg", assignment_group: g_move_src, points_possible: 5, submission_types: "online_upload")
  a_upd = course.assignments.create!(title: "Update Me", assignment_group: g1, points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
  a_del = course.assignments.create!(title: "Delete Me", assignment_group: g1, points_possible: 10, submission_types: "none")

  sec1 = course.course_sections.create!(name: "Sec A")
  sec2 = course.course_sections.create!(name: "Sec B")
  gc = course.group_categories.create!(name: "Teams")
  grp1 = course.groups.create!(name: "Team 1", group_category: gc)
  a_ov = course.assignments.create!(title: "Override Target", assignment_group: g1, group_category: gc, points_possible: 10, submission_types: "online_upload")
  ov_sec = a_ov.assignment_overrides.create!(set: sec1, due_at_overridden: true, due_at: Time.utc(2027, 3, 10, 12, 0, 0))
  ov_del = a_ov.assignment_overrides.create!(set: grp1, due_at_overridden: true, due_at: Time.utc(2027, 3, 12, 12, 0, 0))

  page = course.wiki_pages.create!(title: "Date Details Page #{label}", body: "hello", workflow_state: "active")
  disc = course.discussion_topics.create!(title: "Date Details Disc #{label}", message: "hello", workflow_state: "active")
  quiz = course.quizzes.create!(title: "Date Details Quiz #{label}", workflow_state: "available")

  # Course with students fixtures (for extensions + student 403s + adhoc overrides):
  a_ext = course_s.assignments.create!(title: "Ext Asg", points_possible: 10, submission_types: "online_upload", workflow_state: "published", allowed_attempts: 2)
  a_ext.find_or_create_submission(student1)
  a_ext.find_or_create_submission(student2)
  a_adhoc = course_s.assignments.create!(title: "Adhoc Asg", points_possible: 10, submission_types: "online_upload", workflow_state: "unpublished")
  # Clear auto-created submissions on a_adhoc so adhoc override write tests run without SLM
  Submission.where(assignment_id: a_adhoc.id).delete_all

  {
    "course_id" => course.id,
    "course_s_id" => course_s.id,
    "teacher_id" => teacher.id,
    "teacher_pseudonym" => t_pseudo.id,
    "student1_id" => student1.id,
    "student1_pseudonym" => s1_pseudo.id,
    "student2_id" => student2.id,
    "g1_id" => g1.id,
    "g2_id" => g2.id,
    "g_empty_id" => g_empty.id,
    "g_move_src_id" => g_move_src.id,
    "a_move_id" => a_move.id,
    "a_upd_id" => a_upd.id,
    "a_del_id" => a_del.id,
    "sec1_id" => sec1.id,
    "sec2_id" => sec2.id,
    "gc_id" => gc.id,
    "grp1_id" => grp1.id,
    "a_ov_id" => a_ov.id,
    "ov_sec_id" => ov_sec.id,
    "ov_del_id" => ov_del.id,
    "page_id" => page.id,
    "page_url" => page.url,
    "disc_id" => disc.id,
    "quiz_id" => quiz.id,
    "a_ext_id" => a_ext.id,
    "a_adhoc_id" => a_adhoc.id,
  }
end

# Also ensure read-world courses have a wiki_page, ungraded discussion, and quiz for date_details read parity.
extra_reads = []
Course.active.limit(3).each do |c|
  p = c.wiki_pages.active.first || c.wiki_pages.create!(title: "Parity Page #{c.id}", body: "hi", workflow_state: "active")
  d = c.discussion_topics.where(assignment_id: nil).first || c.discussion_topics.create!(title: "Parity Disc #{c.id}", message: "hi", workflow_state: "active")
  gd = c.discussion_topics.where.not(assignment_id: nil).first
  q = c.quizzes.active.first || c.quizzes.create!(title: "Parity Quiz #{c.id}", workflow_state: "available")
  extra_reads << {
    "course_id" => c.id,
    "page_id" => p.id,
    "page_url" => p.url,
    "disc_id" => d.id,
    "graded_disc_id" => gd&.id,
    "quiz_id" => q.id,
  }
end

# Dedicated isolated course for module-override (selective release) `date_details` parity
# across graded discussion, standalone assignment, wiki page, and quiz.
mod_course = account.courses.create!(name: "Date Details Module Override Parity", workflow_state: "available")
mod_teacher = User.create!(name: "ModOv Teacher")
mod_t_pseudo = ensure_pseudonym(mod_teacher, account)
mod_course.enroll_teacher(mod_teacher, enrollment_state: "active")
mod_student = User.create!(name: "ModOv Student")
mod_s_pseudo = ensure_pseudonym(mod_student, account)
mod_course.enroll_student(mod_student, enrollment_state: "active")
mod_ag = mod_course.assignment_groups.create!(name: "ModOv Group", position: 1)
mod_disc = DiscussionTopic.create_graded_topic!(course: mod_course, title: "ModOv Graded Disc")
mod_asg = mod_course.assignments.create!(
  title: "ModOv Standalone Asg",
  assignment_group: mod_ag,
  points_possible: 10,
  submission_types: "online_upload",
  workflow_state: "published"
)
mod_page = mod_course.wiki_pages.create!(title: "ModOv Page", body: "hi", workflow_state: "active")
mod_quiz = mod_course.quizzes.create!(title: "ModOv Quiz", workflow_state: "available")
mod_cm = mod_course.context_modules.create!(name: "Parity Module 1")
mod_disc.context_module_tags.create!(context_module: mod_cm, context: mod_course, tag_type: "context_module")
mod_asg.context_module_tags.create!(context_module: mod_cm, context: mod_course, tag_type: "context_module")
mod_page.context_module_tags.create!(context_module: mod_cm, context: mod_course, tag_type: "context_module")
mod_quiz.context_module_tags.create!(context_module: mod_cm, context: mod_course, tag_type: "context_module")
mod_ov = mod_cm.assignment_overrides.create!
mod_ov.assignment_override_students.create!(user: mod_student)

# Dedicated isolated course for Wave 5 `include[]=peer_review` (course-level flag + PeerReviewSubAssignment)
# and `include[]=checkpoints` (discussion checkpoints sub-assignments + overrides) parity.
pr_course = account.courses.create!(name: "Wave5 PR & Checkpoints Parity", workflow_state: "available")
pr_course.enable_feature!(:peer_review_allocation_and_grading)
pr_teacher = User.create!(name: "W5 PR Teacher")
pr_t_pseudo = ensure_pseudonym(pr_teacher, account)
pr_course.enroll_teacher(pr_teacher, enrollment_state: "active")
pr_student = User.create!(name: "W5 PR Student")
pr_s_pseudo = ensure_pseudonym(pr_student, account)
pr_course.enroll_student(pr_student, enrollment_state: "active")
pr_sec1 = pr_course.course_sections.create!(name: "PR Sec 1")
pr_ag = pr_course.assignment_groups.create!(name: "PR Group", position: 1)
pr_plain = pr_course.assignments.create!(
  title: "PR Plain Asg",
  assignment_group: pr_ag,
  points_possible: 10,
  submission_types: "online_text_entry",
  workflow_state: "published"
)
pr_asg = pr_course.assignments.create!(
  title: "PR Parent Asg",
  assignment_group: pr_ag,
  peer_reviews: true,
  peer_review_count: 1,
  points_possible: 20,
  due_at: Time.utc(2027, 5, 10, 12, 0, 0),
  unlock_at: Time.utc(2027, 5, 1, 12, 0, 0),
  lock_at: Time.utc(2027, 5, 20, 12, 0, 0),
  submission_types: "online_text_entry",
  workflow_state: "published"
)
pr_sub = PeerReview::PeerReviewCreatorService.call(
  parent_assignment: pr_asg,
  points_possible: 10,
  due_at: Time.utc(2027, 5, 15, 12, 0, 0),
  unlock_at: Time.utc(2027, 5, 11, 12, 0, 0),
  lock_at: Time.utc(2027, 5, 19, 12, 0, 0)
)
pr_parent_ov = AssignmentOverride.create!(
  assignment: pr_asg,
  set: pr_sec1,
  due_at: Time.utc(2027, 5, 12, 12, 0, 0)
)
PeerReview::DateOverriderService.call(
  peer_review_sub_assignment: pr_sub,
  overrides: [{ course_section_id: pr_sec1.id, due_at: Time.utc(2027, 5, 16, 12, 0, 0) }]
)

account.enable_feature!(:discussion_checkpoints)
cp_disc = DiscussionTopic.create_graded_topic!(course: pr_course, title: "CP Graded Disc")
cp_asg = cp_disc.assignment
cp_asg.update!(assignment_group: pr_ag, workflow_state: "published", has_sub_assignments: true)
cp_sub1 = cp_asg.sub_assignments.create!(
  context: pr_course,
  title: cp_asg.title,
  sub_assignment_tag: CheckpointLabels::REPLY_TO_TOPIC,
  points_possible: 5,
  due_at: Time.utc(2027, 6, 5, 12, 0, 0),
  workflow_state: "published"
)
cp_sub2 = cp_asg.sub_assignments.create!(
  context: pr_course,
  title: cp_asg.title,
  sub_assignment_tag: CheckpointLabels::REPLY_TO_ENTRY,
  points_possible: 5,
  due_at: Time.utc(2027, 6, 8, 12, 0, 0),
  workflow_state: "published"
)
cp_parent_ov = AssignmentOverride.create!(assignment: cp_asg, set: pr_sec1, due_at: Time.utc(2027, 6, 10, 12, 0, 0))
AssignmentOverride.create!(
  assignment: cp_sub1,
  parent_override: cp_parent_ov,
  set: pr_sec1,
  due_at: Time.utc(2027, 6, 6, 12, 0, 0)
)
cp_sub1.submissions.where(user: pr_student).first_or_initialize.update!(
  submission_type: "discussion_topic",
  workflow_state: "submitted",
  submitted_at: Time.utc(2027, 6, 4, 12, 0, 0)
)

out = {
  "rails" => build_twin(account, "Rails"),
  "rust" => build_twin(account, "Rust"),
  "extra_reads" => extra_reads,
  "mod_ov_read" => {
    "course_id" => mod_course.id,
    "teacher_id" => mod_teacher.id,
    "teacher_pseudonym" => mod_t_pseudo.id,
    "student_id" => mod_student.id,
    "student_pseudonym" => mod_s_pseudo.id,
    "disc_id" => mod_disc.id,
    "disc_asg_id" => mod_disc.assignment_id,
    "asg_id" => mod_asg.id,
    "page_id" => mod_page.id,
    "quiz_id" => mod_quiz.id,
  },
  "pr_cp_read" => {
    "course_id" => pr_course.id,
    "ag_id" => pr_ag.id,
    "teacher_id" => pr_teacher.id,
    "teacher_pseudonym" => pr_t_pseudo.id,
    "student_id" => pr_student.id,
    "student_pseudonym" => pr_s_pseudo.id,
    "pr_asg_id" => pr_asg.id,
    "pr_plain_id" => pr_plain.id,
    "cp_asg_id" => cp_asg.id,
  },
}
puts "WRITE_FIXTURES=" + JSON.generate(out)
