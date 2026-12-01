# frozen_string_literal: true
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!
root = Account.default
sides = %w[a b].to_h do |side|
  acct = root.sub_accounts.create!(name: "sub #{side}")
  course = Course.create!(name: "Course #{side}", account: acct, workflow_state: "available")
  t = User.create!(name: "deleted teacher #{side}", workflow_state: "registered")
  t.pseudonyms.create!(unique_id: "dt#{side}@example.com", account: root)
  course.enroll_teacher(t, enrollment_state: "active")
  admin = User.create!(name: "admin#{side}", workflow_state: "registered")
  ap = admin.pseudonyms.create!(unique_id: "admin#{side}@example.com", account: root)
  acct.account_users.create!(user: admin)
  t.remove_from_root_account(root)
  [side, { acct: acct.id, ap: ap.id, user: admin.id, course: course.id }]
end
puts({ sides: }.to_json)
