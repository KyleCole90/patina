# frozen_string_literal: true
# Setup for Wave 11 Target 3 Gate 1: accounts#settings (announcements, alerts, custom ToS),
# AlertsController (account + course), and web AccountNotificationsController.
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
u = User.create!(name: "Nobody")
ps = u.pseudonyms.create!(unique_id: "nobody@example.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: root)
u.register!
(root.terms_of_service || root.create_terms_of_service!(terms_type: "default")).update!(passive: false)
root.settings[:terms_changed_at] = Time.now.utc
root.save!
puts({ user: u.id, ps: ps.id }.to_json)
