# frozen_string_literal: true

# Gate 1 seed for calendar-notify: TestImmediately notifications (which Rails
# builds dashboard messages for but writes no stream item) on calendar event,
# reservation and wiki page writes. A course with a teacher and two students
# (confirmed email channels), a weekly series of 3 events, a single event, a
# published appointment group with one reservation, a published wiki page.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Setting.reset_cache!
RequestStore.clear!
Account.clear_special_account_cache!(force: true)
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(acct, name, channel: true)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: acct, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: "#{name.downcase.tr(" ", ".")}@example.com").confirm! if channel
  # saved preferences: `User#preferences` fills a NULL column, and the dirty
  # record then makes `reserve_for`'s `participant.lock!` raise in Rails
  u.preferences
  u.save!
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
outsider, outsider_p = make_user(root, "Outsider")
course = Course.create!(name: "Biology", course_code: "BIO", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
# an observer linked to s2, and one observing the whole course
obs, _ = make_user(root, "Observer Two")
course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s2.id)
full_obs, _ = make_user(root, "Observer Full")
course.enroll_user(full_obs, "ObserverEnrollment", enrollment_state: "active")
group = course.groups.create!(name: "Lab group")
[s1, s2].each { |s| group.add_user(s, "accepted") }
gev = group.calendar_events.create!(title: "group meet", start_at: Time.utc(2026, 12, 15, 10), end_at: Time.utc(2026, 12, 15, 11))
["Event Date Changed", "New Event Created", "Appointment Canceled By User", "Appointment Reserved By User",
 "Appointment Reserved For User", "Appointment Deleted For User", "Appointment Group Deleted", "Appointment Group Updated", "Appointment Group Published", "Updated Wiki Page", "Web Conference Invitation"].each do |n|
  Notification.create!(name: n, category: "TestImmediately")
end
uuid = SecureRandom.uuid
series = (0..2).map do |i|
  course.calendar_events.create!(title: "weekly", start_at: Time.utc(2026, 12, 14 + (7 * i), 10), end_at: Time.utc(2026, 12, 14 + (7 * i), 11),
                                 series_uuid: uuid, rrule: "FREQ=WEEKLY;INTERVAL=1;COUNT=3", series_head: i.zero? || nil)
end
htmlev = course.calendar_events.create!(title: "rich", description: %(<p>Room <a href="/courses/#{course.id}/pages/notes">notes</a> &amp; <em>more</em></p>), start_at: Time.utc(2026, 12, 16, 12), end_at: Time.utc(2026, 12, 16, 13))
single = course.calendar_events.create!(title: "single", start_at: Time.utc(2026, 12, 16, 10), end_at: Time.utc(2026, 12, 16, 11))
ag = AppointmentGroup.create!(title: "office hours", participants_per_appointment: 4,
                              new_appointments: [["2027-01-05 12:00:00", "2027-01-05 13:00:00"], ["2027-01-05 13:00:00", "2027-01-05 14:00:00"]],
                              contexts: [course])
ag.publish!
slot1, slot2 = ag.appointments.order(:id).to_a
pending_ag = AppointmentGroup.create!(title: "later hours", participants_per_appointment: 2,
                                      new_appointments: [["2027-01-06 12:00:00", "2027-01-06 13:00:00"]], contexts: [course])
res = slot1.reserve_for(s1, s1)
res2 = slot1.reserve_for(s2, s2)
page = course.wiki_pages.create!(title: "Notes", body: "<p>v1</p>", workflow_state: "active")
[series, single, gev, ag, page].flatten.each { |r| r.update_columns(created_at: 2.days.ago, updated_at: 2.days.ago) }
Message.delete_all
DelayedMessage.delete_all
StreamItem.delete_all
puts({ root: root.id, course: course.id, group: group.id, gev: gev.id, htmlev: htmlev.id, head: series[0].id, mid: series[1].id, single: single.id, ag: ag.id, pending_ag: pending_ag.id,
       slot1: slot1.id, slot2: slot2.id, res: res.id, res2: res2.id, page: page.url,
       s2: s2.id, teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id }.to_json)
