# frozen_string_literal: true
# Setup for Wave 11 Target 3 Gate 1: accounts#settings (announcements, alerts, custom ToS),
# AlertsController (account + course), and web AccountNotificationsController.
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
admin = User.create!(name: "Admin")
pa = admin.pseudonyms.create!(unique_id: "admin@example.com", account: root)
root.account_users.create!(user: admin)
term = root.enrollment_terms.create!(name: "T1", start_at: 1.week.ago, end_at: 1.month.from_now)
course = Course.create!(name: "C", account: root, enrollment_term: term, workflow_state: "available")
stu = User.create!(name: "Stu", workflow_state: "registered")
tea = User.create!(name: "Tea", workflow_state: "registered")
course.enroll_student(stu, enrollment_state: "active")
course.enroll_teacher(tea, enrollment_state: "active")
EnrollmentState.find_each(&:ensure_current_state)
Course.where(id: course.id).update_all(updated_at: 1.day.ago)
User.where(id: [stu.id, tea.id]).update_all(updated_at: 1.day.ago)
puts({ account_id: root.id, admin: pa.id, term: term.id, course: course.id }.to_json)
