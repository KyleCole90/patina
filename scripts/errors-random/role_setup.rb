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
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  t = User.create!(name: "teacher#{side}", workflow_state: "registered")
  tp = t.pseudonyms.create!(unique_id: "teacher#{side}@example.com", account: root)
  t.communication_channels.create!(path: "teacher#{side}@example.com", path_type: "email") { |cc| cc.workflow_state = "active" }
  course.enroll_teacher(t, enrollment_state: "active")
  course.custom_gradebook_columns.create!(title: "Notes")
  [side, { course: course.id, tp: tp.id, user: t.id }]
end
puts({ sides: }.to_json)
