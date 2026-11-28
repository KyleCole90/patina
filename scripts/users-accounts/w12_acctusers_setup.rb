# frozen_string_literal: true
# Setup for wave 10 Gate 1: GET /profile/settings parity diff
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
admin = User.create!(name: "Admin Zed")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
root.account_users.create!(user: admin)
token = admin.access_tokens.create!(purpose: "w12").full_token
%w[testuser\ Bravo testuser\ Alpha testuser\ Charlie Delta\ Person].each_with_index do |n, i|
  u = User.create!(name: n)
  u.pseudonyms.create!(account: root, unique_id: "u#{i}@example.com", sis_user_id: (%w[s_20 S10 s-3][i] if i < 3))
end
root.enable_feature!(:temporary_enrollments)
course = Course.create!(name: "Temp Course", account: root, workflow_state: "available")
provider = User.create!(name: "Provider Pat")
provider.pseudonyms.create!(account: root, unique_id: "provider@example.com")
course.enroll_teacher(provider, enrollment_state: "active")
recipient = User.create!(name: "Recipient Ray")
recipient.pseudonyms.create!(account: root, unique_id: "recipient@example.com")
te = course.enroll_teacher(recipient, enrollment_state: "active")
te.update!(temporary_enrollment_source_user_id: provider.id)
gone = User.create!(name: "Gone User")
gone.pseudonyms.create!(account: root, unique_id: "gone@example.com", sis_user_id: "GONE1")
gone.destroy
student = User.create!(name: "Student Only")
student_p = student.pseudonyms.create!(account: root, unique_id: "student@example.com")
puts({ pseudonyms: { admin: admin_p.id, student: student_p.id }, token:, root: root.id, gone: gone.id }.to_json)
