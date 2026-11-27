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
admin = User.create!(name: "Admin One")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
root.account_users.create!(user: admin)
student = User.create!(name: "Student One")
student_p = student.pseudonyms.create!(account: root, unique_id: "student@example.com")
folder = Folder.assert_path("test", root)
r1 = AccountReport.new(user: admin, account: root, report_type: "student_assignment_outcome_map_csv")
r1.attachment = Attachment.create!(folder:, context: root, filename: "test.txt", uploaded_data: StringIO.new("test file"))
r1.workflow_state = "complete"; r1.start_at = 2.minutes.ago; r1.end_at = 1.minute.ago
r1.save!
r2 = AccountReport.create!(user: admin, account: root, report_type: "student_assignment_outcome_map_csv", workflow_state: "running")
r3 = AccountReport.new(user: admin, account: root, report_type: "grade_export_csv")
r3.attachment = Attachment.create!(folder:, context: root, filename: "grades.csv", uploaded_data: StringIO.new("a,b"))
r3.workflow_state = "complete"; r3.save!
puts({ pseudonyms: { admin: admin_p.id, student: student_p.id }, root: root.id, reports: [r1.id, r2.id, r3.id] }.to_json)
