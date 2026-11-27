# frozen_string_literal: true
# Fixtures for assignments#index with grading periods: a course-owned group
# and a term (account) group, a closed period, teacher/student/admin/outsider.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "igp_#{key}_#{tag}@example.com", account:)
  u
end
teacher = mk(account, "IGP Teacher", "t", tag)
student = mk(account, "IGP Student", "s", tag)
outsider = mk(account, "IGP Outsider", "o", tag)
admin = mk(account, "IGP Admin", "a", tag)
account.account_users.create!(user: admin)

c1 = account.courses.create!(name: "IGP Course Group", workflow_state: "available")
g1 = c1.grading_period_groups.create!(title: "Course GPs")
g1.grading_periods.create!(title: "Past", start_date: 3.months.ago, end_date: 1.month.ago, close_date: 2.weeks.ago)
g1.grading_periods.create!(title: "Now", start_date: 1.month.ago, end_date: 2.months.from_now, weight: 40)

term = account.enrollment_terms.create!(name: "IGP Term")
g2 = account.grading_period_groups.create!(title: "Account GPs", weighted: true)
g2.enrollment_terms << term
g2.grading_periods.create!(title: "Term P1", start_date: 2.months.ago, end_date: 1.month.from_now, close_date: 2.months.from_now)
c2 = account.courses.create!(name: "IGP Term Group", workflow_state: "available", enrollment_term: term)

[c1, c2].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  c.assignments.create!(title: "A1", points_possible: 10, due_at: 1.week.from_now, workflow_state: "published")
end
puts "IGP_FIXTURES=" + JSON.generate(c1: c1.id, c2: c2.id, teacher: teacher.pseudonym.id, student: student.pseudonym.id,
                                     outsider: outsider.pseudonym.id, admin: admin.pseudonym.id)
