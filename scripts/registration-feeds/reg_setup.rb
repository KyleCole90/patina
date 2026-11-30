# frozen_string_literal: true
# Setup for wave 14 registration: creation_pending users with a channel, as communication_channels_spec builds them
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
TermsOfService.ensure_terms_for_account(Account.default).update!(passive: ENV["TERMS"] != "true")
def ccu(name, email)
  u = User.create!(name: name) { |x| x.workflow_state = "creation_pending" }
  cc = u.communication_channels.create!(path: email) { |c| c.workflow_state = "unconfirmed" }
  [u, cc]
end
u1, c1 = ccu("Reg One", "one@example.com")
u2, c2 = ccu("Reg Two", "two@example.com")
u3, c3 = ccu("Reg Three", "asdf@qwerty.com")
u3.accept_terms; u3.save!
taken = User.create!(name: "Taken") { |x| x.workflow_state = "registered" }
taken.pseudonyms.create!(unique_id: "asdf@qwerty.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
u4, c4 = ccu("Reg Four", "four@example.com")
u4.accept_terms; u4.save!
puts({ account_id: Account.default.id, u1: u1.id, u2: u2.id, u3: u3.id, u4: u4.id, taken: taken.id,
       c1: c1.confirmation_code, c2: c2.confirmation_code, c3: c3.confirmation_code, c4: c4.confirmation_code }.to_json)
