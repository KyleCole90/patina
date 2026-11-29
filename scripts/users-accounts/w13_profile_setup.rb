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
root.authentication_providers.where(auth_type: "canvas").first_or_create! if root.authentication_providers.active.where(auth_type: "canvas").none?
u = User.create!(name: "Walter White", sortable_name: "White, Walter")
ps = u.pseudonyms.create!(unique_id: "ww@example.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: root)
ps.update_column(:authentication_provider_id, nil)
u.register!
cc1 = u.communication_channels.create!(path: "ww@example.com", path_type: "email") { |c| c.workflow_state = "active" }
cc2 = u.communication_channels.create!(path: "walter_white@example.com", path_type: "email") { |c| c.workflow_state = "active" }
v = User.create!(name: "Jesse Pinkman")
pv = v.pseudonyms.create!(unique_id: "jp@example.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: root)
v.communication_channels.create!(path: "jp@example.com", path_type: "email") { |c| c.workflow_state = "active" }
root.settings[:can_add_pronouns] = true
root.save!
a = User.create!(name: "Ad Min")
pa = a.pseudonyms.create!(unique_id: "adm@example.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: root)
a.register!
root.account_users.create!(user: a)
puts({ adm: pa.id, ps: ps.id, cc1: cc1.id, cc2: cc2.id, pv: pv.id }.to_json)
