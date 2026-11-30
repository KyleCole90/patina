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
n = Notification.create!(name: "New Announcement", category: "Announcement")
def mk(name, root)
  u = User.create!(name: name, workflow_state: "registered", preferences: { fixture: true })
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  u
end
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  teacher = mk("teacher#{side}", root)
  course.enroll_teacher(teacher, enrollment_state: "active")
  student = mk("someone#{side}", root)
  cc = student.communication_channels.create!(path: "someone#{side}@example.com")
  cc.workflow_state = "active"; cc.save!
  course.enroll_user(student, "StudentEnrollment", enrollment_state: :active)
  NotificationPolicy.find_or_create_by!(notification: n, communication_channel: cc).update!(frequency: "immediately")
  other = mk("other#{side}", root)
  occ = other.communication_channels.create!(path: "other#{side}@example.com")
  occ.workflow_state = "active"; occ.save!
  course.enroll_user(other, "StudentEnrollment", enrollment_state: :active)
  course.enroll_user(mk("quiet#{side}", root), "StudentEnrollment", enrollment_state: :active)
  ann = course.announcements.create!(title: "something", message: "hello my favorite section!", user: teacher)
  tok = teacher.access_tokens.create!(purpose: "a", developer_key: DeveloperKey.default).full_token
  [side, { course: course.id, ann: ann.id, tok: tok, pid: teacher.pseudonyms.first.id }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
