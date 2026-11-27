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
mk = lambda do |name, tz|
  u = User.create!(name:, time_zone: tz)
  [u, u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")]
end
utc, utc_p = mk.call("Teacher Utc", nil)
den, den_p = mk.call("Teacher Denver", "America/Denver")
other, other_p = mk.call("Other Person", nil)
current = Course.create!(name: "Current Course", account: root)
c1 = Course.create!(name: "Date Adjust Course", account: root, start_at: Time.utc(2026, 1, 5, 14, 30), conclude_at: Time.utc(2026, 5, 1, 0, 0))
c2 = Course.create!(name: "Date Remove Course", account: root, start_at: Time.utc(2025, 8, 20, 7, 0))
c3 = Course.create!(name: "No Dates", account: root)
[current, c1, c2, c3].each { |c| c.enroll_teacher(utc, enrollment_state: "active"); c.enroll_teacher(den, enrollment_state: "active") }
puts({ pseudonyms: { utc: utc_p.id, den: den_p.id, other: other_p.id },
       users: { utc: utc.id, den: den.id }, current: current.id }.to_json)
