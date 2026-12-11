# frozen_string_literal: true

# Gate 1 seed for wave 22 calendar-dash (from w21 calendar-notify):
# multi-course AG, section sub-context AG, group-category AG, slot delete &
# last-slot cascade, rrule series create/update, child_event_data create/update,
# and admin-edited user-context calendar events.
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
  u.preferences
  u.save!
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
ta_sec2, ta_sec2_p = make_user(root, "TA Two")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
s3, s3_p = make_user(root, "Student Three")
obs, _ = make_user(root, "Observer Two")
outsider, outsider_p = make_user(root, "Outsider")

c1 = Course.create!(name: "Biology", course_code: "BIO", account: root, workflow_state: "available")
c2 = Course.create!(name: "Chemistry", course_code: "CHM", account: root, workflow_state: "available")
sec1 = c1.course_sections.create!(name: "Section A")
sec2 = c1.course_sections.create!(name: "Section B")

c1.enroll_teacher(teacher, enrollment_state: "active")
c2.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_ta(ta_sec2, section: sec2, enrollment_state: "active", limit_privileges_to_course_section: true)
c1.enroll_student(s1, section: sec1, enrollment_state: "active")
c1.enroll_student(s2, section: sec2, enrollment_state: "active")
c2.enroll_student(s2, enrollment_state: "active")
c2.enroll_student(s3, enrollment_state: "active")
c1.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s2.id)

gc = c1.group_categories.create!(name: "Lab Teams")
g1 = gc.groups.create!(name: "Team Alpha", context: c1)
g1.add_user(s1, "accepted")
g1.add_user(s2, "accepted")
g2 = gc.groups.create!(name: "Team Beta", context: c1)
c1.enroll_student(s3, section: sec1, enrollment_state: "active")
g2.add_user(s3, "accepted")

["Event Date Changed", "New Event Created", "Appointment Canceled By User", "Appointment Reserved By User",
 "Appointment Reserved For User", "Appointment Deleted For User", "Appointment Group Deleted",
 "Appointment Group Updated", "Appointment Group Published"].each do |n|
  Notification.create!(name: n, category: "TestImmediately")
end

# 1. Multi-course AG
mc_ag = AppointmentGroup.create!(
  title: "Multi Office Hours",
  participants_per_appointment: 3,
  new_appointments: [["2027-01-10 12:00:00", "2027-01-10 13:00:00"], ["2027-01-10 13:00:00", "2027-01-10 14:00:00"]],
  contexts: [c1, c2]
)
mc_ag.publish!
mc_slot1, mc_slot2 = mc_ag.appointments.order(:id).to_a
mc_res_s1 = mc_slot1.reserve_for(s1, s1)
mc_res_s2 = mc_slot1.reserve_for(s2, s2)

# 2. Section-restricted AG (sec1 only)
sec_ag = AppointmentGroup.create!(
  title: "Sec A Hours",
  participants_per_appointment: 2,
  new_appointments: [["2027-01-11 12:00:00", "2027-01-11 13:00:00"], ["2027-01-11 13:00:00", "2027-01-11 14:00:00"]],
  contexts: [c1],
  sub_context_codes: ["course_section_#{sec1.id}"]
)
sec_ag.publish!
sec_slot1, sec_slot2 = sec_ag.appointments.order(:id).to_a
sec_res_s1 = sec_slot1.reserve_for(s1, s1)

# 3. Group-signup AG
grp_ag = AppointmentGroup.create!(
  title: "Group Demos",
  participants_per_appointment: 2,
  new_appointments: [["2027-01-12 12:00:00", "2027-01-12 13:00:00"], ["2027-01-12 13:00:00", "2027-01-12 14:00:00"]],
  contexts: [c1],
  sub_context_codes: ["group_category_#{gc.id}"]
)
grp_ag.publish!
grp_slot1, grp_slot2 = grp_ag.appointments.order(:id).to_a
grp_res = grp_slot1.reserve_for(g1, s1)

# 4. Single-slot AG (to test last-slot delete cascading to AG delete)
one_ag = AppointmentGroup.create!(
  title: "Final Slot",
  participants_per_appointment: 2,
  new_appointments: [["2027-01-13 12:00:00", "2027-01-13 13:00:00"]],
  contexts: [c1]
)
one_ag.publish!
one_slot = one_ag.appointments.order(:id).first
one_slot.reserve_for(s1, s1)

# 5. Series & single & child-event parent & user event
uuid = SecureRandom.uuid
series = (0..2).map do |i|
  c1.calendar_events.create!(
    title: "Weekly Lab",
    start_at: Time.utc(2026, 12, 14 + (7 * i), 10),
    end_at: Time.utc(2026, 12, 14 + (7 * i), 11),
    series_uuid: uuid,
    rrule: "FREQ=WEEKLY;INTERVAL=1;COUNT=3",
    series_head: i.zero? || nil
  )
end
single = c1.calendar_events.create!(
  title: "Single Lecture",
  start_at: Time.utc(2026, 12, 16, 10),
  end_at: Time.utc(2026, 12, 16, 11)
)
parent_ev = c1.calendar_events.new(
  title: "Sectioned Exam",
  start_at: Time.utc(2026, 12, 18, 10),
  end_at: Time.utc(2026, 12, 18, 11),
  child_event_data: [
    { context_code: "course_section_#{sec1.id}", start_at: "2026-12-18T10:00:00Z", end_at: "2026-12-18T11:00:00Z" }
  ]
)
parent_ev.updating_user = teacher
parent_ev.save!

user_ev = s1.calendar_events.create!(
  title: "Personal Note",
  start_at: Time.utc(2026, 12, 20, 10),
  end_at: Time.utc(2026, 12, 20, 11)
)

[series, single, parent_ev, user_ev, mc_ag, sec_ag, grp_ag, one_ag].flatten.each do |r|
  r.update_columns(created_at: 2.days.ago, updated_at: 2.days.ago)
end
del_ev = c1.calendar_events.create!(title: "Gone", start_at: Time.utc(2026, 12, 20, 10), end_at: Time.utc(2026, 12, 20, 11))
del_ev.destroy
# a teacher and a student in Denver, with dates on either side of a local midnight
tzt, tzt_p = make_user(root, "Zone Teacher")
tzs, tzs_p = make_user(root, "Zone Student")
tzt.update!(time_zone: "Mountain Time (US & Canada)")
tzs.update!(time_zone: "America/Denver")
c2.enroll_teacher(tzt, enrollment_state: "active")
c2.enroll_student(tzs, enrollment_state: "active")
tz_asg = c2.assignments.create!(title: "Late night lab", due_at: Time.utc(2026, 12, 10, 3, 30), points_possible: 10,
                                submission_types: "online_text_entry", workflow_state: "published")
tz_asg.submit_homework(tzs, submission_type: "online_text_entry", body: "done")
c2.assignments.create!(title: "Next year quiz", due_at: Time.utc(2027, 1, 1, 6, 0), points_possible: 5,
                       submission_types: "online_text_entry", workflow_state: "published")
c2.calendar_events.create!(title: "Evening review", start_at: Time.utc(2026, 12, 11, 2), end_at: Time.utc(2026, 12, 11, 3))
tzconv = tzt.initiate_conversation([tzs])
tzmsg = tzconv.add_message("hello zone", root_account_id: root.id)
inv, inv_p = make_user(root, "Invited Ivy")
c2.enroll_student(inv, enrollment_state: "invited")
c1.enroll_student(inv, enrollment_state: "invited")
c1.enroll_ta(inv, enrollment_state: "invited", allow_multiple_enrollments: true)
conv = teacher.initiate_conversation([s1])
conv.add_message("hi", root_account_id: root.id)
conv.update!(workflow_state: "read")
Message.delete_all
DelayedMessage.delete_all
StreamItem.delete_all

puts({
  root: root.id, c1: c1.id, c2: c2.id, sec1: sec1.id, sec2: sec2.id, gc: gc.id, g1: g1.id, g2: g2.id,
  mc_ag: mc_ag.id, mc_slot1: mc_slot1.id, mc_slot2: mc_slot2.id, mc_res_s1: mc_res_s1.id, mc_res_s2: mc_res_s2.id,
  sec_ag: sec_ag.id, sec_slot1: sec_slot1.id, sec_slot2: sec_slot2.id, sec_res_s1: sec_res_s1.id,
  grp_ag: grp_ag.id, grp_slot1: grp_slot1.id, grp_slot2: grp_slot2.id, grp_res: grp_res.id,
  one_ag: one_ag.id, one_slot: one_slot.id,
  head: series[0].id, mid: series[1].id, single: single.id, parent_ev: parent_ev.id, user_ev: user_ev.id,
  s1: s1.id, s2: s2.id, conv: conv.conversation_id, del_ev: del_ev.id, tzconv: tzconv.conversation_id, tzmsg: tzmsg.id, tzs: tzs.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, ta_sec2_p: ta_sec2_p.id,
  inv_p: inv_p.id, tzt_p: tzt_p.id, tzs_p: tzs_p.id, s1_p: s1_p.id, s2_p: s2_p.id, s3_p: s3_p.id, outsider_p: outsider_p.id
}.to_json)
