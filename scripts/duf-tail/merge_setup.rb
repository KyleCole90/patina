# frozen_string_literal: true
# Gate 1 fixture for users#merge_into with enrollments (people/users_spec "admin merge"):
# twin sides a (Rails) and b (Rust), each an admin, a common course and two students
# with a login, a confirmed channel, the common course and a course of their own.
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
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
sides = %w[a b].to_h do |side|
  Timecop.freeze(now) do
    admin = User.create!(name: "admin #{side}", workflow_state: "registered")
    ap = admin.pseudonyms.create!(unique_id: "admin#{side}@example.com", account: root)
    root.account_users.create!(user: admin)
    common = Course.create!(name: "common #{side}", account: root, workflow_state: "available")
    mk = lambda do |n|
      s = User.create!(name: "Student #{n} #{side}")
      s.register!
      s.pseudonyms.create!(unique_id: "student#{n}#{side}@example.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: root)
      s.communication_channels.create(path: "student#{n}#{side}_cc@example.com").confirm!
      common.enroll_user(s).accept!
      own = Course.create!(name: "own #{n} #{side}", account: root, workflow_state: "available")
      own.enroll_student(s, enrollment_state: "active")
      s
    end
    s1 = mk.call(1)
    s2 = mk.call(2)
    [side, { s1: s1.id, s2: s2.id, admin_p: ap.id, common: common.id }]
  end
end
puts({ now: now.iso8601, sides: }.to_json)
