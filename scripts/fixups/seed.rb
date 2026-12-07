# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the fixups gate 1 (Rust bugs wave 18 found).
# Prints one JSON line with the ids the cases use.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES.each do |cls|
  CanvasPartman::PartitionManager.create(cls).create_partition(Time.utc(2026, 5, 4), graceful: true)
end

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
_outsider, outsider_p = make_user(root, "Out Sider")

term = root.enrollment_terms.create!(name: "Term One")
course = root.courses.create!(name: "Course One", workflow_state: "available", enrollment_term: term)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
group = course.groups.create!(name: "Group One")
group.add_user(s1)
group.add_user(teacher)

ag1 = course.assignment_groups.create!(name: "AG1")
ag2 = course.assignment_groups.create!(name: "AG2")
asg = course.assignments.create!(title: "A1", submission_types: "online_text_entry", points_possible: 10,
                                 workflow_state: "published", assignment_group: ag1)
asg2 = course.assignments.create!(title: "A2", submission_types: "online_text_entry", points_possible: 5,
                                  workflow_state: "published", assignment_group: ag2)
asg.grade_student(s1, grade: "8", grader: teacher)
asg2.grade_student(s1, grade: "2", grader: teacher)
unpub = course.assignments.create!(title: "Hidden", submission_types: "online_upload", points_possible: 3,
                                   workflow_state: "unpublished", assignment_group: ag1)

# a graded quiz still `created`, with no assignment yet (the API create
# without a quiz_type leaves one like this)
quiz = course.quizzes.create!(title: "Q1", quiz_type: "practice_quiz")
quiz.update_columns(quiz_type: "assignment")
og_root = course.root_outcome_group

page = course.wiki_pages.create!(title: "Page One", body: "<p>v1</p>", user: teacher)
topic = course.discussion_topics.create!(title: "T1", message: "<p>t</p>", user: teacher, workflow_state: "active")
ann = course.announcements.create!(title: "Ann", message: "<p>a</p>", user: teacher)
gann = group.announcements.create!(title: "GAnn", message: "<p>g</p>", user: teacher)

# LTI 1.1 tools: one with selection placements, one in the course nav
tool = course.context_external_tools.create!(
  name: "Sel Tool", consumer_key: "key", shared_secret: "secret", url: "http://tool.example.com/launch",
  privacy_level: "anonymous",
  settings: { homework_submission: { url: "http://tool.example.com/hw" }, resource_selection: { url: "http://tool.example.com/rs" } }
)
nav_tool = course.context_external_tools.create!(
  name: "Nav Tool", consumer_key: "key", shared_secret: "secret", url: "http://tool.example.com/nav",
  privacy_level: "anonymous", settings: { course_navigation: { url: "http://tool.example.com/nav", text: "Nav Tool" } }
)
course.update_columns(lti_context_id: nil)

# grading periods on the root account, for the course's term
gp_set = root.grading_period_groups.create!(title: "GP Set", weighted: false)
gp_set.enrollment_terms << term
gp1 = gp_set.grading_periods.create!(title: "GP1", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 6, 30), close_date: Time.utc(2026, 7, 7))
gp2 = gp_set.grading_periods.create!(title: "GP2", start_date: Time.utc(2026, 7, 1), end_date: Time.utc(2026, 12, 31), close_date: Time.utc(2027, 1, 7))
term2 = root.enrollment_terms.create!(name: "Term Two")

Delayed::Job.delete_all

puts JSON.generate(
  root: root.id, course: course.id, group: group.id, term: term.id, term2: term2.id,
  asg: asg.id, asg2: asg2.id, unpub: unpub.id, ag1: ag1.id, ag2: ag2.id, quiz: quiz.id, og_root: og_root.id,
  page_url: page.url, page_id: page.id, topic: topic.id, ann: ann.id, gann: gann.id,
  tool: tool.id, nav_tool: nav_tool.id, gp_set: gp_set.id, gp1: gp1.id, gp2: gp2.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id, s1_id: s1.id
)
