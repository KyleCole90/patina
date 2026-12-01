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
  u = User.create!(name: "fs#{side}", workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: "fs#{side}@example.com", password: "Password1!", password_confirmation: "Password1!", account: root)
  [side, { email: p.unique_id, user: u.id, pid: p.id }]
end
puts({ sides: }.to_json)
