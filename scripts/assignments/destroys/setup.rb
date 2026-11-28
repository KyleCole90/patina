# frozen_string_literal: true
# Twin fixtures (one per server) for assignment and assignment group destroys
# that cascade over submissions and active assignments.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "dst_#{key}_#{tag}@example.com", account:)
  u
end
teacher = mk(account, "DST Teacher", "t", tag)
student = mk(account, "DST Student", "s", tag)
out = { teacher: teacher.pseudonym.id }
%w[rails rust].each do |side|
  course = account.courses.create!(name: "DST #{side}", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  keep = course.assignment_groups.create!(name: "Keep")
  doomed = course.assignment_groups.create!(name: "Doomed")
  submitted = course.assignments.create!(title: "Submitted", points_possible: 5, submission_types: "online_text_entry",
                                         assignment_group: keep, workflow_state: "published")
  submitted.submit_homework(student, submission_type: "online_text_entry", body: "x")
  web_one = course.assignments.create!(title: "Web Delete", points_possible: 5, submission_types: "online_text_entry",
                                       assignment_group: keep, workflow_state: "published")
  web_one.submit_homework(student, submission_type: "online_text_entry", body: "y")
  g1 = course.assignments.create!(title: "In Doomed 1", assignment_group: doomed, workflow_state: "published")
  g2 = course.assignments.create!(title: "In Doomed 2", assignment_group: doomed, workflow_state: "unpublished")
  mod = course.context_modules.create!(name: "M")
  mod.evaluate_for(student)
  out[side] = { course: course.id, submitted: submitted.id, web_one: web_one.id, doomed: doomed.id, keep: keep.id, g1: g1.id, g2: g2.id }
end
puts "DST_FIXTURES=" + JSON.generate(out)
