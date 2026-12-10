# frozen_string_literal: true

# Seeds fixtures for Wave E2 Gate 1 checks:
# - submissions/downloads#show + anonymous_downloads#show error/auth paths
# - submissions#show outcome_proficiency + entered_grade with penalty + anonymous missing
# - submissions/previews#show anonymous missing + unauthorized
# - gradebooks#update_submission HTML response, non-hash, anonymous_id, provisional limits
# - submissions_api#for_students bookmarked multi-page Link + invalid page=2

require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
site_admin = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
root.enable_feature!(:non_scoring_rubrics)
root.enable_feature!(:account_level_mastery_scales)
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

t1, t1_p = make_user(root, "Teacher One")
t2, t2_p = make_user(root, "Teacher Two")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
outsider, outsider_p = make_user(root, "Outsider E2")

course = root.courses.create!(name: "Wave E2 Course", course_code: "WE2", workflow_state: "available")
course.enroll_teacher(t1, enrollment_state: "active")
course.enroll_teacher(t2, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

# Letter-graded assignment with late penalty for entered_grade + outcome_proficiency
asg = course.assignments.create!(
  title: "Letter Penalty HW",
  points_possible: 100,
  grading_type: "letter_grade",
  workflow_state: "published",
  submission_types: "online_text_entry,online_upload",
  due_at: 2.days.ago
)
sub1 = asg.find_or_create_submission(s1)
sub1.update!(
  submission_type: "online_text_entry",
  body: "answer",
  workflow_state: "graded",
  submitted_at: 1.day.ago,
  score: 80.0,
  grade: "B-",
  points_deducted: 10.0,
  late_policy_status: "late",
  graded_at: 1.hour.ago,
  grader: t1
)
sub2 = asg.find_or_create_submission(s2)
sub2.update!(
  submission_type: "online_text_entry",
  body: "answer 2",
  workflow_state: "graded",
  submitted_at: 3.days.ago,
  score: 95.0,
  grade: "A",
  graded_at: 1.hour.ago,
  grader: t1
)

# Anonymous + moderated assignment (grader_count = 1)
asg_mod = course.assignments.create!(
  title: "Mod Anon E2",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry",
  anonymous_grading: true,
  moderated_grading: true,
  grader_count: 1,
  final_grader: t1
)
sub_mod1 = asg_mod.find_or_create_submission(s1)
sub_mod2 = asg_mod.find_or_create_submission(s2)
asg_mod.grade_student(s1, grader: t1, grade: "8", provisional: true)

def tok(u, p)
  t = u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "w21-e2")
  { token: t.full_token, user_id: u.id, login: p.unique_id }
end

puts JSON.generate({
  root: root.id,
  course: course.id,
  asg: asg.id,
  asg_mod: asg_mod.id,
  sub_mod1_anon: sub_mod1.anonymous_id,
  sub_mod2_anon: sub_mod2.anonymous_id,
  t1: t1.id, t1_p: t1_p.id,
  t2: t2.id, t2_p: t2_p.id,
  s1: s1.id, s1_p: s1_p.id,
  s2: s2.id, s2_p: s2_p.id,
  outsider: outsider.id, outsider_p: outsider_p.id,
  users: {
    t1: tok(t1, t1_p),
    t2: tok(t2, t2_p),
    s1: tok(s1, s1_p),
    s2: tok(s2, s2_p),
    outsider: tok(outsider, outsider_p),
  }
})
