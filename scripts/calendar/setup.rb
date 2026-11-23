# frozen_string_literal: true
# Seeds a rich calendar test world in the current DB (slot 7) and prints JSON
# with tokens and IDs for rust/scripts/calendar/http_diff.py.

require "json"

# Reset calendar/account/course tables cleanly via ActiveRecord
# (caller runs on canvas_test_7; start from clean state)
Account.where("id > 0").where.not(workflow_state: "site_admin").destroy_all if false

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
root.settings[:show_scheduler] = true
root.save!

sub_vis = root.sub_accounts.create!(
  name: "Sub Visible Manual",
  account_calendar_visible: true,
  account_calendar_subscription_type: "manual"
)
sub_auto = root.sub_accounts.create!(
  name: "Sub Auto Subscribe",
  account_calendar_visible: true,
  account_calendar_subscription_type: "auto"
)
sub_hidden = root.sub_accounts.create!(
  name: "Sub Hidden",
  account_calendar_visible: false,
  account_calendar_subscription_type: "manual"
)
sub_nested = sub_vis.sub_accounts.create!(
  name: "Nested Visible Sub",
  account_calendar_visible: true,
  account_calendar_subscription_type: "manual"
)

def make_user(root, name, email)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: email, account: root, workflow_state: "active")
  u.communication_channels.create!(path: email, path_type: "email", workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "calendar_diff", developer_key: DeveloperKey.default)
  [u, tok.full_token, p.id]
end

admin, admin_tok, _ = make_user(root, "Cal Admin", "cal_admin@example.com")
root.account_users.create!(user: admin)
teacher, teacher_tok, _ = make_user(root, "Cal Teacher", "cal_teacher@example.com")
student1, student1_tok, _ = make_user(root, "Cal Student One", "cal_student1@example.com")
student2, student2_tok, _ = make_user(root, "Cal Student Two", "cal_student2@example.com")
observer, observer_tok, _ = make_user(root, "Cal Observer", "cal_observer@example.com")
outsider, outsider_tok, _ = make_user(root, "Cal Outsider", "cal_outsider@example.com")
tz_user, tz_user_tok, _ = make_user(root, "Cal TZ User", "cal_tz_user@example.com")
tz_user.update!(time_zone: "America/Denver")

# Associate users with sub_vis and sub_auto so they see account calendars
[teacher, student1].each do |u|
  UserAccountAssociation.find_or_create_by!(user_id: u.id, account_id: sub_vis.id) { |a| a.depth = 1; a.root_account = root }
  UserAccountAssociation.find_or_create_by!(user_id: u.id, account_id: sub_auto.id) { |a| a.depth = 1; a.root_account = root }
  UserAccountAssociation.find_or_create_by!(user_id: u.id, account_id: root.id) { |a| a.depth = 0; a.root_account = root }
end

c1 = Course.create!(name: "Biology 101", account: sub_vis, workflow_state: "available")
c1.timetable_data = { "all" => [{ "weekdays" => "Mon,Wed", "start_time" => "9:00 am", "end_time" => "10:00 am" }] }
c1.save!
sec1 = c1.course_sections.create!(name: "Section A")
sec2 = c1.course_sections.create!(name: "Section B")
c1.enroll_teacher(teacher, enrollment_state: "active", section: sec1)
c1.enroll_student(student1, enrollment_state: "active", section: sec1)
c1.enroll_student(student2, enrollment_state: "active", section: sec2)
obs_enr = c1.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active", section: sec1)
obs_enr.update!(associated_user: student1)
c1.enroll_student(tz_user, enrollment_state: "active", section: sec1)

c2 = Course.create!(name: "Public History", account: root, workflow_state: "available", is_public: true)
c2.enroll_teacher(teacher, enrollment_state: "active")
c2.enroll_student(student1, enrollment_state: "active")

c3 = Course.create!(name: "Unpublished Draft", account: root, workflow_state: "created")
c3.enroll_teacher(teacher, enrollment_state: "active")
c3.enroll_student(student1, enrollment_state: "active")

gc1 = c1.group_categories.create!(name: "Lab Teams")
g1 = gc1.groups.create!(name: "Team Alpha", context: c1)
g1.add_user(student1)

# Calendar events
ev_course = c1.calendar_events.create!(
  title: "Midterm Review",
  description: "Bring notes",
  location_name: "Hall 101",
  location_address: "Main Campus",
  start_at: now + 1.day,
  end_at: now + 1.day + 1.hour,
  important_dates: true
)
ev_allday = c1.calendar_events.create!(
  title: "Fall Holiday",
  start_at: now.beginning_of_day + 2.days,
  end_at: now.beginning_of_day + 2.days,
  all_day: true,
  blackout_date: true
)
ev_undated = c1.calendar_events.create!(
  title: "TBD Event",
  description: "No date yet"
)
ev_parent = c1.calendar_events.create!(
  title: "Section Lecture",
  start_at: now + 3.days,
  end_at: now + 3.days + 1.hour,
  updating_user: teacher,
  child_event_data: [
    { context_code: "course_section_#{sec1.id}", start_at: (now + 3.days).iso8601, end_at: (now + 3.days + 1.hour).iso8601 },
    { context_code: "course_section_#{sec2.id}", start_at: (now + 3.days + 2.hours).iso8601, end_at: (now + 3.days + 3.hours).iso8601 }
  ]
)
series_uuid = SecureRandom.uuid
ev_series1 = c1.calendar_events.create!(
  title: "Daily Standup",
  start_at: now + 4.days,
  end_at: now + 4.days + 30.minutes,
  series_uuid: series_uuid,
  rrule: "FREQ=DAILY;INTERVAL=1;COUNT=2",
  series_head: true
)
ev_series2 = c1.calendar_events.create!(
  title: "Daily Standup",
  start_at: now + 5.days,
  end_at: now + 5.days + 30.minutes,
  series_uuid: series_uuid,
  rrule: "FREQ=DAILY;INTERVAL=1;COUNT=2",
  series_head: false
)
ev_user = student1.calendar_events.create!(
  title: "Study Time",
  start_at: now + 1.day + 3.hours,
  end_at: now + 1.day + 4.hours
)
ev_group = g1.calendar_events.create!(
  title: "Team Sync",
  start_at: now + 2.days + 2.hours,
  end_at: now + 2.days + 3.hours
)
ev_account = sub_vis.calendar_events.create!(
  title: "Campus Closure",
  start_at: now + 2.days + 5.hours,
  end_at: now + 2.days + 6.hours
)
ev_public = c2.calendar_events.create!(
  title: "Open Lecture",
  start_at: now + 1.day + 2.hours,
  end_at: now + 1.day + 3.hours
)

# Appointment groups
ag1 = AppointmentGroup.create!(
  title: "Office Hours",
  description: "Come with questions",
  location_name: "Office 200",
  location_address: "Science Bldg",
  contexts: [c1],
  participants_per_appointment: 2,
  max_appointments_per_participant: 1,
  min_appointments_per_participant: 1,
  participant_visibility: "protected",
  new_appointments: [
    [(now + 2.days + 1.hour).iso8601, (now + 2.days + 2.hours).iso8601],
    [(now + 2.days + 3.hours).iso8601, (now + 2.days + 4.hours).iso8601]
  ]
)
ag1.publish!
slot1 = ag1.appointments.order(:start_at).first
slot2 = ag1.appointments.order(:start_at).second
reservation1 = slot1.reserve_for(student1, student1, comments: "Need help on lab 1")

ag2 = AppointmentGroup.create!(
  title: "Section A Only",
  contexts: [c1],
  sub_context_codes: ["course_section_#{sec1.id}"],
  participant_visibility: "private",
  new_appointments: [
    [(now + 3.days + 1.hour).iso8601, (now + 3.days + 2.hours).iso8601]
  ]
)
ag2.publish!

ag3 = AppointmentGroup.create!(
  title: "Draft AG",
  contexts: [c1],
  new_appointments: [
    [(now + 4.days + 1.hour).iso8601, (now + 4.days + 2.hours).iso8601]
  ]
)

# Group appointment group & multi-context appointment group (wave 3)
ag_group = AppointmentGroup.create!(
  title: "Lab Team Signups",
  contexts: [c1],
  sub_context_codes: ["group_category_#{gc1.id}"],
  participants_per_appointment: 2,
  new_appointments: [
    [(now + 5.days + 1.hour).iso8601, (now + 5.days + 2.hours).iso8601]
  ]
)
ag_group.publish!
group_slot = ag_group.appointments.first
group_slot.reserve_for(g1, student1, comments: "Alpha slot")

ag_multi = AppointmentGroup.create!(
  title: "Cross-Course Office Hours",
  contexts: [c1, c2],
  participants_per_appointment: 3,
  new_appointments: [
    [(now + 6.days + 1.hour).iso8601, (now + 6.days + 2.hours).iso8601]
  ]
)
ag_multi.publish!

# Published assignments (wave 3: type=assignment + overrides + submission + show assignment_<id>)
asg1 = c1.assignments.create!(
  title: "Biology Lab 1",
  due_at: now + 2.days,
  points_possible: 20,
  workflow_state: "published",
  submission_types: "online_text_entry"
)
asg1.submit_homework(student1, submission_type: "online_text_entry", body: "Done")

asg2 = c1.assignments.create!(
  title: "Biology Lab 2",
  due_at: now + 3.days,
  points_possible: 15,
  workflow_state: "published",
  submission_types: "online_text_entry"
)
asg2.assignment_overrides.create!(
  set: sec1,
  title: "Section A",
  due_at: now + 4.days,
  due_at_overridden: true
)

student1.set_preference(:selected_calendar_contexts, ["course_#{c1.id}", "user_#{student1.id}"])
student1.set_preference(:enabled_account_calendars, [sub_vis.id.to_s])
# Persist empty preferences on student2 so Rails 8 pessimistic lock! doesn't raise on dirty serialized NULL
student2.preferences = {}
student2.save!

# Refresh enrollment states so active_by_date matches
Enrollment.find_each { |e| e.recalculate_state if e.respond_to?(:recalculate_state) }

puts JSON.pretty_generate(
  now: now.iso8601,
  root_id: root.id,
  sub_vis_id: sub_vis.id,
  sub_auto_id: sub_auto.id,
  sub_hidden_id: sub_hidden.id,
  sub_nested_id: sub_nested.id,
  admin: admin_tok,
  teacher: teacher_tok,
  student1: student1_tok,
  student2: student2_tok,
  observer: observer_tok,
  outsider: outsider_tok,
  tz_user: tz_user_tok,
  admin_id: admin.id,
  teacher_id: teacher.id,
  student1_id: student1.id,
  student2_id: student2.id,
  observer_id: observer.id,
  tz_user_id: tz_user.id,
  c1_id: c1.id,
  c2_id: c2.id,
  c3_id: c3.id,
  sec1_id: sec1.id,
  sec2_id: sec2.id,
  g1_id: g1.id,
  ev_course_id: ev_course.id,
  ev_allday_id: ev_allday.id,
  ev_undated_id: ev_undated.id,
  ev_parent_id: ev_parent.id,
  ev_series1_id: ev_series1.id,
  ev_series2_id: ev_series2.id,
  ev_user_id: ev_user.id,
  ev_group_id: ev_group.id,
  ev_account_id: ev_account.id,
  ev_public_id: ev_public.id,
  ag1_id: ag1.id,
  ag2_id: ag2.id,
  ag3_id: ag3.id,
  ag_group_id: ag_group.id,
  group_slot_id: group_slot.id,
  ag_multi_id: ag_multi.id,
  asg1_id: asg1.id,
  asg2_id: asg2.id,
  slot1_id: slot1.id,
  slot2_id: slot2.id,
  reservation1_id: reservation1.id
)
