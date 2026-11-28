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
admin = User.create!(name: "Root Admin")
admin_p = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com")
root.account_users.create!(user: admin)
mk = lambda do |name, sortable|
  u = User.create!(name:)
  u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  u.update_columns(sortable_name: sortable) unless sortable == :keep
  u
end
derived = mk.call("Jane Smith", :keep)
custom = mk.call("Bob Jones", "Custom, Sort")
blank = mk.call("Ann Lee", nil)
suffix = mk.call("Sam Ray Jr", :keep)
puts({ pseudonyms: { admin: admin_p.id }, users: [derived.id, custom.id, blank.id, suffix.id] }.to_json)
