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
sub = root.sub_accounts.create!(name: "Stats Sub")
created = Course.create!(name: "Created <b>Course</b>", account: root)
started = Course.create!(name: "Started Course", account: root, start_at: 2.days.ago)
started.offer!
ended = Course.create!(name: "Ended Course", account: root, start_at: 20.days.ago)
ended.update(conclude_at: 1.day.ago)
Course.create!(name: "Sub Course", account: sub, start_at: 3.days.ago).offer!
Course.create!(name: "Old Course", account: root, start_at: 1.year.ago, created_at: 1.year.ago)
admin = User.create!(name: "Admin One")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
root.account_users.create!(user: admin)
student = User.create!(name: "Logged Student")
student_p = student.pseudonyms.create!(account: root, unique_id: "student@example.com")
started.enroll_student(student, enrollment_state: "active")
student_p.update_columns(current_login_at: 2.hours.ago, last_login_at: 3.days.ago)
puts({ pseudonyms: { admin: admin_p.id, student: student_p.id }, root: root.id, sub: sub.id }.to_json)
