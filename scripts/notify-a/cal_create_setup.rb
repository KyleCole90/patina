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
Account.clear_special_account_cache!(force: true); RequestCache.clear
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
Notification.create!(name: "New Event Created", category: "TestImmediately")
Notification.create!(name: "Event Date Changed", category: "TestImmediately")
def mk(name, root)
  u = User.create!(name: name, workflow_state: "registered", preferences: { fixture: true })
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  u
end
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  teacher = mk("teacher#{side}", root)
  course.enroll_teacher(teacher, enrollment_state: "active")
  teacher.communication_channels.create!(path: "teacher#{side}@example.com").confirm!
  student = mk("student#{side}", root)
  student.communication_channels.create!(path: "student#{side}@example.com").confirm!
  course.enroll_student(student, enrollment_state: "active")
  other = mk("other#{side}", root)
  other.communication_channels.create!(path: "other#{side}@example.com").confirm!
  course.enroll_student(other, enrollment_state: "active")
  unpub = Course.create!(name: "Unpub #{side}", account: root, workflow_state: "claimed")
  unpub.enroll_teacher(teacher, enrollment_state: "active")
  unpub.enroll_student(student, enrollment_state: "active")
  ev = course.calendar_events.create!(title: "moving", start_at: Time.utc(2026, 12, 10, 10), end_at: Time.utc(2026, 12, 10, 11))
  ev2 = course.calendar_events.create!(title: "moving web", start_at: Time.utc(2026, 12, 11, 10), end_at: Time.utc(2026, 12, 11, 11))
  [side, { course: course.id, unpub: unpub.id, teacher: teacher.id, ev: ev.id, ev2: ev2.id,
           tpid: teacher.pseudonyms.first.id, spid: student.pseudonyms.first.id,
           tok: teacher.access_tokens.create!(purpose: "d", developer_key: DeveloperKey.default).full_token,
           stok: student.access_tokens.create!(purpose: "d", developer_key: DeveloperKey.default).full_token }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
