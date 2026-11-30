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
n = Notification.create!(name: "Event Date Changed", category: "TestImmediately")
def mk(name, root)
  u = User.create!(name: name, workflow_state: "registered", preferences: { fixture: true })
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  u
end
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  teacher = mk("teacher#{side}", root)
  course.enroll_teacher(teacher, enrollment_state: "active")
  student = mk("student#{side}", root)
  student.communication_channels.create!(path: "student#{side}@example.com").confirm!
  course.enroll_student(student, enrollment_state: "active")
  uuid = SecureRandom.uuid
  series = (0..2).map do |i|
    course.calendar_events.create!(title: "many me", start_at: Time.utc(2026, 11, 24, 0, 1) + (7 * i).days, end_at: Time.utc(2026, 11, 24, 23) + (7 * i).days,
                                   series_uuid: uuid, rrule: "FREQ=WEEKLY;INTERVAL=1;COUNT=3", series_head: i.zero?)
  end
  single = course.calendar_events.create!(title: "single", start_at: Time.utc(2026, 12, 3, 10), end_at: Time.utc(2026, 12, 3, 11))
  same = course.calendar_events.create!(title: "point", start_at: Time.utc(2026, 12, 4, 10), end_at: Time.utc(2026, 12, 4, 10))
  [side, { course: course.id, tok: teacher.access_tokens.create!(purpose: "d", developer_key: DeveloperKey.default).full_token,
           s0: series[0].id, s1: series[1].id, s2: series[2].id, single: single.id, same: same.id }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
