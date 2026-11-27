# frozen_string_literal: true
# Fixtures for assignments#show not-visible flash redirect and ?submitted notice.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "sfl_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "SFL Course", workflow_state: "available")
teacher = mk(account, "SFL Teacher", "t", tag)
s_in = mk(account, "SFL In", "in", tag)
s_out = mk(account, "SFL Out", "out", tag)
course.enroll_teacher(teacher, enrollment_state: "active")
sec = course.course_sections.create!(name: "Visible Section")
course.enroll_student(s_in, enrollment_state: "active", section: sec)
course.enroll_student(s_out, enrollment_state: "active")
hidden = course.assignments.create!(title: "Only Section", points_possible: 5, submission_types: "online_text_entry",
                                    only_visible_to_overrides: true, workflow_state: "published")
hidden.assignment_overrides.create!(set: sec)
open = course.assignments.create!(title: "Open", points_possible: 5, submission_types: "online_text_entry",
                                  workflow_state: "published")
puts "SFL_FIXTURES=" + JSON.generate(course: course.id, hidden: hidden.id, open: open.id, teacher: teacher.pseudonym.id,
                                     s_in: s_in.pseudonym.id, s_out: s_out.pseudonym.id)
