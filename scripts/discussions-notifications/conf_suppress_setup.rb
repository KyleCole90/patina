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
Account.clear_special_account_cache!(force: true); RequestCache.clear
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
PluginSetting.create!(name: "big_blue_button").update_attribute(:settings, { key: "value" })
Notification.create!(name: "Web Conference Invitation", category: "TestImmediately")
root.settings[:suppress_notifications] = true
root.save!
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  t = User.create!(name: "teacher#{side}", workflow_state: "registered", preferences: { fixture: true })
  t.pseudonyms.create!(unique_id: "teacher#{side}@example.com", account: root)
  t.communication_channels.create!(path: "teacher#{side}@example.com").confirm!
  course.enroll_teacher(t, enrollment_state: "active")
  st = User.create!(name: "student#{side}", workflow_state: "registered", preferences: { fixture: true })
  st.communication_channels.create!(path: "student#{side}@example.com").confirm!
  course.enroll_student(st, enrollment_state: "active")
  [side, { course: course.id, tok: t.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
