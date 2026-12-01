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
Account.site_admin.enable_feature!(:archived_grading_schemes)
data = [["A", 0.9], ["B", 0.8], ["F", 0.0]]
# keep course ids clear of account ids so the masks can't confuse them
bump = Account.maximum(:id).to_i + Course.maximum(:id).to_i + 100_000
seq = conn.select_value("SELECT pg_get_serial_sequence(#{conn.quote(Course.quoted_table_name.delete('"'))}, 'id')")
conn.execute("SELECT setval(#{conn.quote(seq)}, #{bump})")
sides = %w[a b].to_h do |side|
  acct = root.sub_accounts.create!(name: "Sub #{side}")
  admin = User.create!(name: "admin#{side}", workflow_state: "registered")
  ap = admin.pseudonyms.create!(unique_id: "admin#{side}@example.com", account: root)
  acct.account_users.create!(user: admin)
  course = Course.create!(name: "Course #{side}", account: acct, workflow_state: "available")
  t = User.create!(name: "teacher#{side}", workflow_state: "registered")
  tp = t.pseudonyms.create!(unique_id: "teacher#{side}@example.com", account: root)
  course.enroll_teacher(t, enrollment_state: "active")
  used = acct.grading_standards.create!(title: "Used", data:)
  free = acct.grading_standards.create!(title: "Free", data:)
  arch = acct.grading_standards.create!(title: "Arch", data:)
  arch.archive!
  course.update!(grading_standard: used)
  c2 = Course.create!(name: "Other #{side}", account: acct, workflow_state: "available")
  %w[Zeta Alpha].each { |n| c2.assignments.create!(title: n, grading_standard: used, grading_type: "letter_grade", points_possible: 10) }
  c2.assignments.create!(title: "Gone", grading_standard: used).destroy
  [side, { teacher: t.id, acct: acct.id, ap: ap.id, tp: tp.id, admin: admin.id, course: course.id, c2: c2.id, used: used.id, free: free.id, arch: arch.id }]
end
puts({ sides: }.to_json)
