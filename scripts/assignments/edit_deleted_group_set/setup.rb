# frozen_string_literal: true
# Fixtures for assignments#edit when the assignment's group set was deleted.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "edg_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "EDG Course", workflow_state: "available")
teacher = mk(account, "EDG Teacher", "t", tag)
student = mk(account, "EDG Student", "s", tag)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
gc1 = course.group_categories.create!(name: "Set One")
gc2 = course.group_categories.create!(name: "Set Two")
course.group_categories.create!(name: "Still Here")
a1 = course.assignments.create!(title: "With Subs", group_category: gc1, submission_types: "online_text_entry", workflow_state: "published")
a2 = course.assignments.create!(title: "No Subs", group_category: gc2, submission_types: "online_text_entry", workflow_state: "published")
a1.submit_homework(student, submission_type: "online_text_entry", body: "x")
gc1.destroy
gc2.destroy
puts "EDG_FIXTURES=" + JSON.generate(course: course.id, a1: a1.id, a2: a2.id, teacher: teacher.pseudonym.id)
