# frozen_string_literal: true
# Gate 1 fixture: a course under an account with profiles on; a teacher, a TA and a student.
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
root.settings[:enable_profiles] = true
root.save!
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  [u, u.pseudonyms.create!(unique_id: "#{name.downcase}@example.com", account: root)]
end
course = Course.create!(name: "Roster", account: root, workflow_state: "available")
t, tp = mk.call("Teacher")
ta, tap = mk.call("TA")
s, sp = mk.call("Student")
course.enroll_teacher(t, enrollment_state: "active")
course.enroll_ta(ta, enrollment_state: "active")
course.enroll_student(s, enrollment_state: "active")
puts({ course: course.id, teacher: t.id, teacher_p: tp.id, ta: ta.id, ta_p: tap.id, student: s.id, student_p: sp.id }.to_json)
