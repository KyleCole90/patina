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
ap = root.authentication_providers.build(auth_type: "saml")
ap.save!
mk = lambda do |name, login, sis = nil, account = root|
  u = User.create!(name:)
  u.accept_terms
  u.register!
  p = account.pseudonyms.build(user: u, unique_id: login, password: "asdfasdf", password_confirmation: "asdfasdf")
  p.sis_user_id = sis
  p.save_without_session_maintenance
  cc = u.communication_channels.create!(path_type: "email", path: login) { |c| c.workflow_state = "active" }
  p.communication_channel = cc
  p.save!
  [u, p]
end
u1, _ = mk.call("Jony Ive", "jony@apple.com", "user_sis_id_01")
u2, _ = mk.call("Steve Jobs", "steve@apple.com", "user_sis_id_02")
admin, admin_p = mk.call("Ad Min", "admin@example.com")
root.account_users.create!(user: admin)
plain, plain_p = mk.call("Plain User", "plain@example.com")
other = Account.create!(name: "new account")
u3, _ = mk.call("Tim Cook", "tim@apple.com", "user_sis_id_03", other)
u4, _ = mk.call("Phil Schiller", "phil@apple.com", "user_sis_id_04")
other.account_users.create!(user: admin)
labels = {}
[[u1, "u1"], [u2, "u2"], [u3, "u3"], [u4, "u4"], [admin, "admin"], [plain, "plain"]].each do |u, l|
  u.reload
  labels[u.id.to_s] = "#{l}_id"
  labels[u.uuid] = "#{l}_uuid"
  labels[u.lti_id] = "#{l}_lti_id" if u.lti_id
end
puts({ pseudonyms: { admin: admin_p.id, plain: plain_p.id }, root: root.id, other: other.id, u1: u1.id, u2: u2.id, u3: u3.id, u4: u4.id, labels: }.to_json)
