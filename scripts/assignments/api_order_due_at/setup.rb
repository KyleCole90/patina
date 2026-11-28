# frozen_string_literal: true
# Fixtures for GET /api/v1/courses/:id/assignments?order_by=due_at.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "aod_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "AOD Course", workflow_state: "available")
teacher = mk(account, "AOD Teacher", "t", tag)
student = mk(account, "AOD Student", "s", tag)
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
sec = course.course_sections.create!(name: "Other")
mk_a = ->(title, due) { course.assignments.create!(title:, due_at: due, points_possible: 1, workflow_state: "published") }
late = mk_a.call("Late", 10.days.from_now)
early = mk_a.call("Early", 2.days.from_now)
undated = mk_a.call("Undated", nil)
same1 = mk_a.call("beta same", 5.days.from_now.change(usec: 0))
same2 = mk_a.call("Alpha same", same1.due_at)
over = mk_a.call("Overridden", 1.day.from_now)
o = over.assignment_overrides.create!(set: sec, due_at: 20.days.from_now, due_at_overridden: true)
gone = mk_a.call("Deleted override", 3.days.from_now)
o2 = gone.assignment_overrides.create!(set: sec, due_at: 30.days.from_now, due_at_overridden: true)
o2.destroy
late_joiner = mk(account, "AOD Late Joiner", "lj", tag)
course.enroll_student(late_joiner, enrollment_state: "active")
puts "AOD_FIXTURES=" + JSON.generate(course: course.id, teacher: teacher.pseudonym.id, student: student.pseudonym.id,
                                     late_joiner: late_joiner.pseudonym.id)
