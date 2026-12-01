# frozen_string_literal: true
# Twin fixtures: course home To Do due labels from applied override dates (w16).
require "json"
root = Account.default(force_create: true)
tag = "w16sd_#{Time.now.to_i}_#{rand(100_000)}"

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  s1, s1p = mk.call("s1")
  course = root.courses.create!(name: "SD", course_code: "SD", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  e = course.enroll_student(s1, enrollment_state: "active")
  sec = e.course_section
  due = 3.days.from_now.change(usec: 0)
  # an override whose due date isn't overridden still shows its due_at
  a1 = course.assignments.create!(title: "A1", submission_types: "online_text_entry", points_possible: 5, only_visible_to_overrides: true)
  o1 = a1.assignment_overrides.create!(set: sec, due_at: due, lock_at: 10.days.from_now)
  o1.update_columns(due_at_overridden: false)
  # two overrides, one without a due date
  a2 = course.assignments.create!(title: "A2", submission_types: "online_text_entry", points_possible: 5, only_visible_to_overrides: true)
  a2.assignment_overrides.create!(set: sec, due_at: due + 1.day)
  o2 = a2.assignment_overrides.create!(set_type: "ADHOC", title: "x")
  o2.assignment_override_students.create!(user: s1)
  o2.override_due_at(nil); o2.save!
  # like da_calendar_dashboard_spec: only another section's override applies
  sec2 = course.course_sections.create!(name: "S2")
  a4 = course.assignments.create!(title: "A4", submission_types: "online_text_entry", points_possible: 10, only_visible_to_overrides: true)
  a4.assignment_overrides.create!(set: sec2, due_at: 2.days.from_now, due_at_overridden: true, title: "test override")
  a3 = course.assignments.create!(title: "A3", submission_types: "online_text_entry", points_possible: 5, due_at: due + 2.days)
  { "teacher_pid" => tp.id, "s1_pid" => s1p.id, "course_id" => course.id, "a1" => a1.id, "a2" => a2.id, "a3" => a3.id, "a4" => a4.id }
end

r = twin(root, tag, "r")
u = twin(root, tag, "u")
puts "FIXTURES=" + JSON.generate("rails" => r, "rust" => u)
