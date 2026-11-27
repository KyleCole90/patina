# frozen_string_literal: true
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

root = Account.default
site_admin = Account.site_admin
site_admin.enable_feature!(:a11y_checker_account_statistics)
root.enable_feature!(:a11y_checker)
root.enable_feature!(:syllabus_versioning)

sub1 = root.sub_accounts.create!(name: "W11 Sub1", root_account: root, sis_source_id: "w11_sub1")
sub1a = sub1.sub_accounts.create!(name: "W11 Sub1a", root_account: root, sis_source_id: "w11_sub1a")

admin = User.create!(name: "W11 ApiAdmin")
admin_p = admin.pseudonyms.create!(unique_id: "w11_api_admin@example.com", password: "password123", password_confirmation: "password123", account: root)
root.account_users.create!(user: admin)
admin_tok = admin.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "w11").full_token

teacher = User.create!(name: "W11 ApiTeacher")
teacher_p = teacher.pseudonyms.create!(unique_id: "w11_api_teacher@example.com", password: "password123", password_confirmation: "password123", account: root, sis_user_id: "w11_t_sis")
teacher_tok = teacher.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "w11").full_token

student = User.create!(name: "W11 ApiStudent")
student.pseudonyms.create!(unique_id: "w11_api_student@example.com", password: "password123", password_confirmation: "password123", account: root)
student_tok = student.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "w11").full_token

gpg = root.grading_period_groups.create!(title: "W11 GPG")
gp1 = gpg.grading_periods.create!(title: "GP1", start_date: 10.days.ago, end_date: 10.days.from_now)
gp2 = gpg.grading_periods.create!(title: "GP2", start_date: 11.days.from_now, end_date: 30.days.from_now)
term = root.enrollment_terms.create!(name: "W11 GP Term", grading_period_group: gpg)

c1 = sub1.courses.create!(name: "W11 Course One", course_code: "W11-1", enrollment_term: term, syllabus_body: "<p>v1</p>")
c1.offer!
c1.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_student(student, enrollment_state: "active")
c1.update!(syllabus_body: "<p>v2</p>")
c1.versions.create!(
  number: (c1.versions.maximum(:number) || 0) + 1,
  yaml: { "syllabus_body" => "<p>v2</p>", "updated_at" => Time.zone.now.utc, "user_id" => teacher.id }.to_yaml
)
AccessibilityCourseStatistic.create!(
  root_account: root,
  course: c1,
  active_issue_count: 7,
  resolved_issue_count: 3,
  workflow_state: "active"
)
# Attachments for storage_quota_used_mb: one < 512, one > 512, one deleted
f = Folder.root_folders(c1).first || c1.folders.create!(name: "course files", root_account: root)
c1.attachments.create!(display_name: "tiny.txt", filename: "tiny.txt", size: 100, folder: f, file_state: "available", root_account: root, content_type: "text/plain")
c1.attachments.create!(display_name: "big.txt", filename: "big.txt", size: 250_000, folder: f, file_state: "available", root_account: root, content_type: "text/plain")
c1.attachments.create!(display_name: "del.txt", filename: "del.txt", size: 500_000, folder: f, file_state: "deleted", root_account: root, content_type: "text/plain")

c2 = sub1a.courses.create!(name: "W11 Course Two", course_code: "W11-2")
c2.offer!

puts({
  root_id: root.id,
  sub1_id: sub1.id,
  c1_id: c1.id,
  c2_id: c2.id,
  teacher_id: teacher.id,
  admin_tok: admin_tok,
  teacher_tok: teacher_tok,
  student_tok: student_tok,
}.to_json)
