# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the routes-calendar-groups-comms gate 1:
# a course with a teacher, students, an outsider, an appointment group
# with one reserved slot, conversations, and a group. Prints one JSON line.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
outsider, outsider_p = make_user(root, "Out Sider")

course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

t = Time.zone.parse("2026-05-10 15:00:00")
ag = AppointmentGroup.create!(title: "Office hours", contexts: [course],
                              new_appointments: [[t, t + 30.minutes], [t + 1.hour, t + 90.minutes]])
ag.publish!
ag.appointments.first.reserve_for(s2, s2)
t2 = Time.zone.parse("2026-06-01 09:00:00")
ag2 = AppointmentGroup.create!(title: "Later", contexts: [course], new_appointments: [[t2, t2 + 30.minutes]])
ag2.publish!
ag_unpub = AppointmentGroup.create!(title: "Draft", contexts: [course], new_appointments: [[t2, t2 + 30.minutes]])

conv = teacher.initiate_conversation([s1])
msg = conv.add_message("hello student one")
conv_archived = teacher.initiate_conversation([s2])
conv_archived.add_message("hi two")
s2.conversations.where(conversation_id: conv_archived.conversation_id).first.update!(workflow_state: "archived")

cat = course.group_categories.create!(name: "Projects")
group = course.groups.create!(name: "Team A", group_category: cat)
group.add_user(s1, "accepted")
acct_group = root.groups.create!(name: "Account Club")
event = course.calendar_events.create!(title: "Lecture", start_at: t, end_at: t + 1.hour)
section = course.default_section

puts({ group: group.id, acct_group: acct_group.id, event: event.id, section: section.id, account: root.id,
       root: root.id, course: course.id,
       teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id,
       ag: ag.id, ag2: ag2.id, ag_unpub: ag_unpub.id,
       conv: conv.conversation_id, conv_msg: msg.id, s2_user: s2.id, conv_archived: conv_archived.conversation_id }.to_json)
