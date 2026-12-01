# frozen_string_literal: true
# Twin worlds for the grading_schemes_json routes: side a for Rails, b for Rust.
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
root.root_outcome_group
sides = %w[a b].to_h do |side|
  sub = root.sub_accounts.create!(name: "Sub #{side}")
  subsub = sub.sub_accounts.create!(name: "SubSub #{side}")
  fresh = sub.sub_accounts.create!(name: "Fresh #{side}")
  [sub, subsub].each(&:root_outcome_group)
  course = Course.create!(name: "Course #{side}", account: subsub, workflow_state: "available")
  course2 = Course.create!(name: "Course2 #{side}", account: fresh, workflow_state: "available")
  t = User.create!(name: "teacher#{side}", workflow_state: "registered")
  tp = t.pseudonyms.create!(unique_id: "teacher#{side}@example.com", account: root)
  course.enroll_teacher(t, enrollment_state: "active")
  course2.enroll_teacher(t, enrollment_state: "active")
  s = User.create!(name: "student#{side}", workflow_state: "registered")
  sp = s.pseudonyms.create!(unique_id: "student#{side}@example.com", account: root)
  course.enroll_student(s, enrollment_state: "active")
  admin = User.create!(name: "admin#{side}", workflow_state: "registered")
  ap = admin.pseudonyms.create!(unique_id: "admin#{side}@example.com", account: root)
  sub.account_users.create!(user: admin)
  [side, { course: course.id, course2: course2.id, sub: sub.id, subsub: subsub.id, fresh: fresh.id, tp: tp.id, sp: sp.id, ap: ap.id,
           teacher: t.id, student: s.id, admin: admin.id }]
end
puts({ sides: }.to_json)
