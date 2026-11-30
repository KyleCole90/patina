# frozen_string_literal: true
# Twin courses with a closed grading period: an account admin may change a group's
# weight (account_membership_allows), a teacher may not.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "acg_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk("ACG Teacher", "t", tag)
admin = mk("ACG Admin", "a", tag)
student = mk("ACG Student", "s", tag)
Account.default.account_users.create!(user: admin)
out = {}
%w[rails rust].each do |side|
  term = Account.default.enrollment_terms.create!(name: "ACG term #{tag} #{side}")
  gpg = Account.default.grading_period_groups.create!(title: "ACG gpg #{side}")
  gpg.enrollment_terms << term
  gpg.grading_periods.create!(title: "Closed", start_date: 3.months.ago, end_date: 2.months.ago, close_date: 1.month.ago)
  gpg.grading_periods.create!(title: "Open", start_date: 2.months.ago, end_date: 2.months.from_now, close_date: 3.months.from_now)
  course = Account.default.courses.create!(name: "ACG", workflow_state: "available", enrollment_term: term)
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  group = course.assignment_groups.create!(name: "ACG Group", group_weight: 10)
  other = course.assignment_groups.create!(name: "ACG Other", group_weight: 20)
  a = course.assignments.create!(title: "ACG Old", points_possible: 5, assignment_group: group, due_at: 75.days.ago, workflow_state: "published")
  out[side] = { course: course.id, group: group.id, other: other.id, a: a.id, term: term.id, gpg: gpg.id,
                teacher: teacher.pseudonym.id, admin: admin.pseudonym.id, teacher_user: teacher.id, admin_user: admin.id, student_user: student.id }
end
puts "FIXTURES=" + JSON.generate(out)
