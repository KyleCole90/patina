# frozen_string_literal: true
# Fixtures for assignment_groups grading_period_id filters and the
# closed grading period check on assignment group updates.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "ggp_#{key}_#{tag}@example.com", account:)
  u
end
teacher = mk(account, "GGP Teacher", "t", tag)
student = mk(account, "GGP Student", "s", tag)
admin = mk(account, "GGP Admin", "a", tag)
account.account_users.create!(user: admin)
course = account.courses.create!(name: "GGP Course", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
group = course.grading_period_groups.create!(title: "GPs")
closed = group.grading_periods.create!(title: "Closed", start_date: 4.months.ago, end_date: 2.months.ago, close_date: 1.month.ago)
open = group.grading_periods.create!(title: "Open", start_date: 2.months.ago, end_date: 2.months.from_now)
g_closed = course.assignment_groups.create!(name: "Has Closed")
g_open = course.assignment_groups.create!(name: "Open Only")
course.assignments.create!(title: "Old", points_possible: 5, due_at: 3.months.ago, assignment_group: g_closed, workflow_state: "published")
course.assignments.create!(title: "New", points_possible: 5, due_at: 1.week.from_now, assignment_group: g_closed, workflow_state: "published")
course.assignments.create!(title: "Open A", points_possible: 5, due_at: 2.weeks.from_now, assignment_group: g_open, workflow_state: "published")
course.assignments.create!(title: "Undated", points_possible: 5, assignment_group: g_open, workflow_state: "published")
puts "GGP_FIXTURES=" + JSON.generate(course: course.id, closed: closed.id, open: open.id, g_closed: g_closed.id, g_open: g_open.id,
                                     teacher: teacher.pseudonym.id, student: student.pseudonym.id, admin: admin.pseudonym.id)
