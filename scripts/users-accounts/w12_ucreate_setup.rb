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
root.canvas_authentication_provider.update!(self_registration: "all")
root.terms_of_service || TermsOfService.ensure_terms_for_account(root)
root.terms_of_service.update!(passive: false)
root.allow_self_enrollment!
root.save!
mk = lambda do |name, login, password: nil|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: login, password:, password_confirmation: password)
  [u, p]
end
admin, admin_p = mk.call("Ad Min", "admin@example.com")
root.account_users.create!(user: admin)
sa = Account.site_admin
sa.account_users.create!(user: admin)
sa.authentication_providers.create!(auth_type: "facebook")
plain, plain_p = mk.call("Plain User", "plain@example.com")
taken, _ = mk.call("Tak En", "taken@example.com")
kid, _ = mk.call("Kid Student", "kid@example.com", password: "lolwut12")
code = kid.generate_observer_pairing_code
kid2, _ = mk.call("Kid Two", "kid2@example.com", password: "lolwut12")
code2 = kid2.generate_observer_pairing_code
course = Course.create!(name: "Join Course", account: root, workflow_state: "available")
course.update!(self_enrollment: true)
puts({ pseudonyms: { admin: admin_p.id, plain: plain_p.id }, site_admin: sa.id, root: root.id, course: course.id, join: course.self_enrollment_code, pairing: code.code, pairing2: code2.code, kid: kid.id }.to_json)
