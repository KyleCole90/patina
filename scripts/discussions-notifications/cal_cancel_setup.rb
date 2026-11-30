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
Notification.create! name: "Appointment Canceled By User", category: "TestImmediately"
def user(root, name, course, kind)
  u = User.create!(name: name, workflow_state: "registered", preferences: { fixture: true })
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root)
  kind == :teacher ? course.enroll_teacher(u, enrollment_state: "active") : course.enroll_student(u, enrollment_state: "active")
  [u, u.access_tokens.create!(purpose: "c", developer_key: DeveloperKey.default).full_token]
end
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  teacher, ttok = user(root, "teacher#{side}", course, :teacher)
  teacher.communication_channels.create!(path: "teacher#{side}@example.com", path_type: "email").confirm
  me, mtok = user(root, "me#{side}", course, :student)
  ag = AppointmentGroup.create!(title: "something", participants_per_appointment: 4,
                                new_appointments: [["2027-01-01 12:00:00", "2027-01-01 13:00:00"], ["2027-01-01 13:00:00", "2027-01-01 14:00:00"]], contexts: [course])
  ag.publish!
  r1 = ag.appointments.first.reserve_for(me, me)
  r2 = ag.appointments.last.reserve_for(me, me)
  past = AppointmentGroup.create!(title: "past", participants_per_appointment: 2,
                                  new_appointments: [["2026-01-01 12:00:00", "2026-01-01 13:00:00"]], contexts: [course])
  past.publish!
  r3 = past.appointments.first.reserve_for(me, me)
  r4 = ag.appointments.first.reserve_for(user(root, "other#{side}", course, :student)[0], teacher)
  ag3 = AppointmentGroup.create!(title: "switch", participants_per_appointment: 3, max_appointments_per_participant: 1,
                                 new_appointments: [["2027-02-01 12:00:00", "2027-02-01 13:00:00"], ["2027-02-01 13:00:00", "2027-02-01 14:00:00"]], contexts: [course])
  ag3.publish!
  r5 = ag3.appointments.first.reserve_for(me, me)
  [side, { course: course.id, ttok: ttok, mtok: mtok, r1: r1.id, r2: r2.id, r3: r3.id, r4: r4.id, r5: r5.id, slot: ag3.appointments.last.id }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
