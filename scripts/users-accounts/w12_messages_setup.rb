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
sa = User.create!(name: "Site Admin")
sa_p = sa.pseudonyms.create!(account: Account.site_admin, unique_id: "sa@example.com")
Account.site_admin.account_users.create!(user: sa)
teacher = User.create!(name: "Teacher <One>")
teacher_p = teacher.pseudonyms.create!(account: root, unique_id: "teacher@example.com")
empty = User.create!(name: "Nobody")
m1 = Message.create!(user: teacher, to: "teacher@example.com", subject: "Assignment Submitted: A & B", body: "Line 1\n<b>2</b> \"q\" 'x'",
                     html_body: "<p>hi</p>", path_type: "email", notification_name: "Assignment Submitted", from_name: "Instructure Canvas",
                     workflow_state: "sent", sent_at: 1.minute.ago, created_at: 2.minutes.ago)
m2 = Message.create!(user: teacher, to: "8015551234@txt.example.com", subject: "SMS one", body: "short", path_type: "sms",
                     notification_name: "Assignment Resubmitted", workflow_state: "staged", created_at: 1.minute.ago)
puts({ pseudonyms: { sa: sa_p.id, teacher: teacher_p.id }, teacher: teacher.id, empty: empty.id }.to_json)
