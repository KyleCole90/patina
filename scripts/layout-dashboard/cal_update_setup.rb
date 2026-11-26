# frozen_string_literal: true
# Seeds slot DB for Gate 1 HTTP parity on calendar_event create/update
# (child_event_data, remove_child_events, series context_code moves, AG move refusal).
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

Account.site_admin
root = Account.default
root.manually_created_courses_account

def mk_user(root, name)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, "_")}@example.com")
  UserAccountAssociation.find_or_create_by!(user: u, account: root, depth: 0)
  token = u.access_tokens.create!(purpose: "gate").full_token
  { id: u.id, pseudonym_id: p.id, token: }
end

teacher = mk_user(root, "Teacher")
student = mk_user(root, "Student")
other_teacher = mk_user(root, "Other Teacher")

t_user = User.find(teacher[:id])
s_user = User.find(student[:id])
ot_user = User.find(other_teacher[:id])

c1 = root.courses.create!(name: "Course One", workflow_state: "available")
c2 = root.courses.create!(name: "Course Two", workflow_state: "available")
c_refused = root.courses.create!(name: "Refused Course", workflow_state: "available")

c1.enroll_teacher(t_user, enrollment_state: "active")
c1.enroll_student(s_user, enrollment_state: "active")
c2.enroll_teacher(t_user, enrollment_state: "active")
c_refused.enroll_teacher(ot_user, enrollment_state: "active")

sec1 = c1.default_section
sec2 = c1.course_sections.create!(name: "Section B")
other_sec = c2.default_section

# Event with child event for update & remove_child_events tests
ev_with_child = c1.calendar_events.build(
  title: "Sectioned Event",
  child_event_data: {
    "0" => {
      start_at: "2026-12-10T12:00:00Z",
      end_at: "2026-12-10T13:00:00Z",
      context_code: sec1.asset_string
    }
  }
)
ev_with_child.updating_user = t_user
ev_with_child.save!

ev_with_child2 = c1.calendar_events.build(
  title: "Sectioned Event Two",
  child_event_data: {
    "0" => {
      start_at: "2026-12-11T12:00:00Z",
      end_at: "2026-12-11T13:00:00Z",
      context_code: sec1.asset_string
    }
  }
)
ev_with_child2.updating_user = t_user
ev_with_child2.save!

ev_plain = c1.calendar_events.create!(
  title: "Plain Event",
  start_at: Time.utc(2026, 12, 12, 10, 0, 0),
  end_at: Time.utc(2026, 12, 12, 11, 0, 0),
  user: t_user
)

# Series events (3 occurrences) for same-context, move-one, move-following, move-all, remove_child_events
def mk_series(course, user, title, day)
  uuid = "11111111-2222-4333-8444-55555555555#{day}"
  rrule = "FREQ=DAILY;INTERVAL=1;COUNT=3"
  (0..2).map do |i|
    course.calendar_events.create!(
      title:,
      start_at: Time.utc(2026, 12, day + i, 14, 0, 0),
      end_at: Time.utc(2026, 12, day + i, 15, 0, 0),
      user:,
      rrule:,
      series_uuid: uuid,
      series_head: (i == 0)
    )
  end
end

s_same = mk_series(c1, t_user, "Series Same", 1)
s_move_one = mk_series(c1, t_user, "Series Move One", 4)
s_move_all = mk_series(c1, t_user, "Series Move All", 7)
s_move_foll = mk_series(c1, t_user, "Series Move Foll", 10)
s_rm_child = mk_series(c1, t_user, "Series Rm Child", 13)

ag = AppointmentGroup.create!(
  title: "Office Hours",
  participants_per_appointment: 2,
  new_appointments: [[Time.utc(2026, 12, 20, 12, 0, 0), Time.utc(2026, 12, 20, 13, 0, 0)]],
  contexts: [c1]
)
ag.publish!
ag_appt = ag.appointments.first

puts JSON.generate({
  users: { teacher:, student:, other_teacher: },
  courses: { c1: c1.id, c2: c2.id, c_refused: c_refused.id },
  sections: { sec1: sec1.id, sec2: sec2.id, other_sec: other_sec.id },
  events: {
    ev_with_child: ev_with_child.id,
    ev_with_child2: ev_with_child2.id,
    ev_plain: ev_plain.id,
    s_same: s_same.map(&:id),
    s_move_one: s_move_one.map(&:id),
    s_move_all: s_move_all.map(&:id),
    s_move_foll: s_move_foll.map(&:id),
    s_rm_child: s_rm_child.map(&:id),
    ag_appt: ag_appt.id,
  }
})
