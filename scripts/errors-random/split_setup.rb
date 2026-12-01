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
sides = %w[a a2 b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  t = User.create!(name: "teacher#{side}", workflow_state: "registered")
  tp = t.pseudonyms.create!(unique_id: "teacher#{side}@example.com", account: root)
  course.enroll_teacher(t, enrollment_state: "active")
  studs = (1..7).map do |i|
    u = User.create!(name: "s#{i}#{side}", workflow_state: "registered")
    u.pseudonyms.create!(unique_id: "s#{i}#{side}@example.com", account: root)
    course.enroll_student(u, enrollment_state: "active")
    u
  end
  cat = course.group_categories.create!(name: "Existing")
  old = cat.groups.create!(name: "Old", context: course)
  old.add_user(studs[0], "accepted")
  cap = course.group_categories.create!(name: "Capped", group_limit: 2)
  [side, { course: course.id, tp: tp.id, sp: studs[1].pseudonyms.first.id, cat: cat.id, cap: cap.id }]
end
puts({ sides: }.to_json)
