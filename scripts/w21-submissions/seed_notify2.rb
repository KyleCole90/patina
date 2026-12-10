# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for Wave 21 grade_student notifications:
# - Submission Graded (first grade, regrade within 1 hour, excused, score in email, observer)
# - Submission Grade Changed (regrade > 1 hour after graded_at)
# - Manually posted, unpublished course, concluded course (no send)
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
Account.clear_special_account_cache!(force: true)

def make_user(root, name, prefs: {}, tz: nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  u.preferences.merge!(prefs) unless prefs.empty?
  u.save! unless prefs.empty?
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  cc = u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p, cc]
end

teacher, teacher_p, _ = make_user(root, "Teacher One")
s1, s1_p, s1_cc = make_user(root, "Student One")
s2, s2_p, s2_cc = make_user(root, "Student Two", prefs: { send_scores_in_emails: true }, tz: "America/Denver")
obs1, obs1_p, _ = make_user(root, "Observer Named", prefs: { send_observed_names_in_notifications: true, send_scores_in_emails: true })
obs2, obs2_p, _ = make_user(root, "Observer Plain")

course = root.courses.create!(name: "Course One", course_code: "C101", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
course.enroll_user(obs1, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)
course.enroll_user(obs2, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)

a_fresh = course.assignments.create!(title: "Fresh HW", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
a_regrade_old = course.assignments.create!(title: "Old Graded", submission_types: "online_text_entry", points_possible: 20, workflow_state: "published")
sub_old = a_regrade_old.grade_student(s1, grade: "10", grader: teacher)[0]
sub_old.update_columns(graded_at: Time.utc(2026, 5, 4, 9, 0, 0), posted_at: Time.utc(2026, 5, 4, 9, 0, 0))
sub_old2 = a_regrade_old.grade_student(s2, grade: "12", grader: teacher)[0]
sub_old2.update_columns(graded_at: Time.utc(2026, 5, 4, 9, 0, 0), posted_at: Time.utc(2026, 5, 4, 9, 0, 0))

a_regrade_recent = course.assignments.create!(title: "Recent Graded", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
sub_rec = a_regrade_recent.grade_student(s1, grade: "5", grader: teacher)[0]
sub_rec.update_columns(graded_at: Time.utc(2026, 5, 4, 11, 30, 0), posted_at: Time.utc(2026, 5, 4, 11, 30, 0))

a_manual = course.assignments.create!(title: "Manual HW", submission_types: "online_text_entry", points_possible: 10, workflow_state: "published")
a_manual.ensure_post_policy(post_manually: true)

n_graded = Notification.create!(name: "Submission Graded", category: "Grading", delay_for: 0)
Notification.create!(name: "Submission Grade Changed", category: "Grading", delay_for: 0)
Notification.create!(name: "Submission Posted", category: "Grading", delay_for: 0)

# Give s2 daily summary for Submission Graded to test summary path too
NotificationPolicy.create!(notification: n_graded, communication_channel: s2_cc, frequency: "daily")

puts({
  root: root.id, site_admin: site_admin.id,
  teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id,
  teacher: teacher.id, s1: s1.id, s2: s2.id,
  course: course.id, a_fresh: a_fresh.id, a_regrade_old: a_regrade_old.id,
  a_regrade_recent: a_regrade_recent.id, a_manual: a_manual.id,
}.to_json)
