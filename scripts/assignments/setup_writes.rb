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

# Also ensure read-world courses have a wiki_page, ungraded discussion, graded discussion with
# a context_module override (selective release), and quiz for date_details read parity.
extra_reads = []
Course.active.limit(3).each_with_index do |c, idx|
  p = c.wiki_pages.active.first || c.wiki_pages.create!(title: "Parity Page #{c.id}", body: "hi", workflow_state: "active")
  d = c.discussion_topics.where(assignment_id: nil).first || c.discussion_topics.create!(title: "Parity Disc #{c.id}", message: "hi", workflow_state: "active")
  gd = c.discussion_topics.where.not(assignment_id: nil).first
  q = c.quizzes.active.first || c.quizzes.create!(title: "Parity Quiz #{c.id}", workflow_state: "available")
  mod_ov_disc_id = nil
  mod_ov_asg_id = nil
  mod_ov_standalone_asg_id = nil
  mod_ov_page_id = nil
  if idx == 0
    ag = c.assignment_groups.active.first || c.assignment_groups.create!(name: "Parity Group")
    mod_disc = DiscussionTopic.create_graded_topic!(
      course: c,
      title: "Module Override Graded Disc #{c.id}",
      message: "hi",
      assignment_group: ag,
      points_possible: 10
    )
    mod_asg = mod_disc.assignment
    mod_standalone_asg = c.assignments.create!(
      title: "Module Override Standalone Asg #{c.id}",
      assignment_group: ag,
      points_possible: 10,
      submission_types: "online_upload",
      workflow_state: "published"
    )
    mod_page = c.wiki_pages.create!(
      title: "Module Override Page #{c.id}",
      body: "hi",
      workflow_state: "active"
    )
    cm = c.context_modules.create!(name: "Parity Module 1")
    mod_disc.context_module_tags.create!(context_module: cm, context: c, tag_type: "context_module")
    mod_standalone_asg.context_module_tags.create!(context_module: cm, context: c, tag_type: "context_module")
    mod_page.context_module_tags.create!(context_module: cm, context: c, tag_type: "context_module")
    ov = cm.assignment_overrides.create!
    stu = c.student_enrollments.active.first&.user
    ov.assignment_override_students.create!(user: stu) if stu
    mod_ov_disc_id = mod_disc.id
    mod_ov_asg_id = mod_asg.id
    mod_ov_standalone_asg_id = mod_standalone_asg.id
    mod_ov_page_id = mod_page.id
  end
  extra_reads << {
    "course_id" => c.id,
    "page_id" => p.id,
    "page_url" => p.url,
    "disc_id" => d.id,
    "graded_disc_id" => gd&.id,
    "mod_ov_disc_id" => mod_ov_disc_id,
    "mod_ov_asg_id" => mod_ov_asg_id,
    "mod_ov_standalone_asg_id" => mod_ov_standalone_asg_id,
    "mod_ov_page_id" => mod_ov_page_id,
    "quiz_id" => q.id,
  }
end

out = {
  "rails" => build_twin(account, "Rails"),
  "rust" => build_twin(account, "Rust"),
  "extra_reads" => extra_reads,
}
puts "WRITE_FIXTURES=" + JSON.generate(out)
