# frozen_string_literal: true

# Seeds fixtures for Wave D (Gradebook APIs & pages):
# - non-UTC timezone for gradebook_history API + invalid date/grader_id
# - custom_gradebook_columns reorder/data/bulk_update edge shapes
# - update_final_grade_overrides edge shapes
# - grading_rubrics pagination
# - late_policy validation edge cases
# - save_assignment_order missing param, change_gradebook_column_size numeric param
# - show_submissions_upload anonymous presenter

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
root.enable_feature!(:final_grades_override)
site_admin.enable_feature!(:optimized_grading_rubrics)
Account.clear_special_account_cache!(force: true)

def make_user(root, name, tz: nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

now = Time.zone.parse("2026-05-04 12:00:00 UTC")

teacher, teacher_p = make_user(root, "Teacher TZ", tz: "America/Denver")
s1, s1_p = make_user(root, "Student One")

course = root.courses.create!(name: "GB Wave D Course", course_code: "GBD1", workflow_state: "available", time_zone: "America/Denver")
course.enable_feature!(:final_grades_override)
course.settings = course.settings.merge(allow_final_grade_override: "true")
course.save!
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")

asg = course.assignments.create!(
  title: "HW 1",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_text_entry"
)
sub = asg.find_or_create_submission(s1)
sub.update!(workflow_state: "graded", score: 9, grade: "9", grader: teacher, graded_at: Time.zone.parse("2026-05-04 03:00:00 UTC"))

asg_anon = course.assignments.create!(
  title: "Anon Upload",
  points_possible: 10,
  workflow_state: "published",
  submission_types: "online_upload",
  anonymous_grading: true
)
sub_anon = asg_anon.find_or_create_submission(s1)
Progress.create!(
  context: asg_anon,
  user: teacher,
  tag: "submissions_reupload",
  workflow_state: "completed",
  completion: 100,
  results: {
    comments: [
      {
        id: 77,
        submission: { user_id: s1.id, user_name: s1.name, anonymous_id: sub_anon.anonymous_id },
        attachments: [{ id: 88, display_name: "notes.txt", filename: "notes.txt" }]
      }
    ],
    ignored_files: ["bad/ignored.txt"]
  }
)

col = course.custom_gradebook_columns.create!(title: "Notes", position: 1)

r1 = course.rubrics.create!(title: "Alpha Rubric", points_possible: 5, data: [])
r2 = course.rubrics.create!(title: "Beta Rubric", points_possible: 5, data: [])
r1.associate_with(course, course, purpose: "bookmark")
r2.associate_with(course, course, purpose: "bookmark")

# Separate course for late policy creation tests (no published assignments yet)
c_lp = root.courses.create!(name: "LP Course", course_code: "LP1", workflow_state: "available")
c_lp.enroll_teacher(teacher, enrollment_state: "active")

def tok(u, p)
  t = u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "w21-gb-d")
  { token: t.full_token, user_id: u.id, login: p.unique_id }
end

puts JSON.generate({
  root: root.id,
  course: course.id,
  c_lp: c_lp.id,
  asg: asg.id,
  asg_anon: asg_anon.id,
  col: col.id,
  teacher: teacher.id,
  teacher_p: teacher_p.id,
  s1: s1.id,
  s1_p: s1_p.id,
  users: {
    teacher: tok(teacher, teacher_p),
    s1: tok(s1, s1_p),
  }
})
