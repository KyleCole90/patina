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
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  [u, p]
end
admin, admin_p = mk.call("Ad Min")
root.account_users.create!(user: admin)
teacher, teacher_p = mk.call("Tea Cher")
sub = root.sub_accounts.create!(name: "Sub One")
root.settings[:sub_account_includes] = true
root.settings[:global_includes] = true
root.save!
puts({ pseudonyms: { admin: admin_p.id, teacher: teacher_p.id }, root: root.id, sub: sub.id }.to_json)
