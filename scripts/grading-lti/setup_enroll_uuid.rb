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
Account.site_admin
root = Account.default
admin = User.create!(name: "EN Admin")
ap = admin.pseudonyms.create!(unique_id: "en_admin@example.com", account: root).id
root.account_users.create!(user: admin)
out = { root_id: root.id, admin_p: ap }
%w[r u].each do |tw|
  c = root.courses.create!(name: "EN #{tw}", workflow_state: "available")
  u = User.create!(name: "EN S #{tw}")
  u.pseudonyms.create!(unique_id: "en_s_#{tw}@example.com", account: root)
  out[tw] = { course_id: c.id, user_id: u.id }
end
puts out.to_json
