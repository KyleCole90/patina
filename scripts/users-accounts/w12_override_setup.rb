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
u = User.create!(name: "Self User")
u_p = u.pseudonyms.create!(account: root, unique_id: "self@example.com")
o = User.create!(name: "Other User")
o_p = o.pseudonyms.create!(account: root, unique_id: "other@example.com")
puts({ pseudonyms: { me: u_p.id, other: o_p.id }, me: u.id }.to_json)
