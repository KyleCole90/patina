# frozen_string_literal: true

# Gate 1 seed for wave 24 calendar: the calendar-dash seed plus SIS ids and
# the rows each case set needs (CALENDAR_W24_SET).
require "json"
require "stringio"
set = ENV["CALENDAR_W24_SET"].to_s
ENV["CALENDAR_DASH_SET"] = "cal"
out = StringIO.new
orig = $stdout
$stdout = out
begin
  load "/usr/src/app/rust/scripts/calendar-dash/seed.rb"
ensure
  $stdout = orig
end
s = JSON.parse(out.string.lines.grep(/\A\{/).last)
root = Account.find(s["root"])
c1 = Course.find(s["c1"])
sec1 = CourseSection.find(s["sec1"])
sec2 = CourseSection.find(s["sec2"])
g1 = Group.find(s["g1"])
s1 = User.find(s["s1"])
sec1.update_columns(sis_source_id: "SEC1")
sec2.update_columns(integration_id: "INT2")
c1.update_columns(sis_source_id: "C1SIS")
g1.update_columns(sis_source_id: "G1SIS")
s1.pseudonyms.first.update_columns(sis_user_id: "S1SIS")
asg = c1.assignments.create!(title: "Due soon", due_at: Time.utc(2026, 12, 15, 10), workflow_state: "published")
s["asg"] = asg.id

conn = ActiveRecord::Base.connection
garbage = lambda do |sql|
  conn.execute("SET session_replication_role = replica")
  conn.execute(sql)
  conn.execute("SET session_replication_role = DEFAULT")
end
case set
when "garbage"
  # an appointment slot whose group row is gone
  slot = CalendarEvent.find(s["one_slot"])
  garbage.call("DELETE FROM appointment_group_contexts WHERE appointment_group_id = #{slot.context_id}")
  garbage.call("DELETE FROM appointment_group_sub_contexts WHERE appointment_group_id = #{slot.context_id}")
  garbage.call("DELETE FROM appointment_groups WHERE id = #{slot.context_id}")
  # events of a context type Rails has no constant for
  ev = c1.calendar_events.create!(title: "Odd", start_at: Time.utc(2026, 12, 16, 10), end_at: Time.utc(2026, 12, 16, 11))
  ev.update_columns(context_type: "Foo")
  s["odd_ev"] = ev.id
  # a sub assignment without a parent row
  parent = c1.assignments.create!(title: "Orphan parent", due_at: Time.utc(2026, 12, 17, 10), workflow_state: "published")
  sub = parent.sub_assignments.create!(context: c1, title: "Orphan", sub_assignment_tag: "reply_to_topic",
                                       due_at: Time.utc(2026, 12, 17, 10), workflow_state: "published")
  parent.update_column(:has_sub_assignments, true)
  garbage.call("UPDATE assignments SET parent_assignment_id = 999999 WHERE id = #{sub.id}")
  s["orphan_sub"] = sub.id
end
puts s.to_json
