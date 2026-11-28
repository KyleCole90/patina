# frozen_string_literal: true
# Fixtures for assignment override create/update uniqueness validation errors.
require "json"

account = Account.default
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(account, name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "ovv_#{key}_#{tag}@example.com", account:)
  u
end
course = account.courses.create!(name: "OVV Course", workflow_state: "available")
teacher = mk(account, "OVV Teacher", "t", tag)
s1 = mk(account, "OVV S1", "s1", tag)
s2 = mk(account, "OVV S2", "s2", tag)
course.enroll_teacher(teacher, enrollment_state: "active")
sec = course.course_sections.create!(name: "Sec")
[s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active", section: sec) }
asg = course.assignments.create!(title: "Ov", points_possible: 5, workflow_state: "published")
asg.assignment_overrides.create!(set: sec, due_at: 3.days.from_now, due_at_overridden: true)
adhoc = asg.assignment_overrides.create!(set_type: "ADHOC", due_at: 4.days.from_now, due_at_overridden: true, title: "1 student")
adhoc.assignment_override_students.create!(user: s1)
other = asg.assignment_overrides.create!(set_type: "ADHOC", due_at: 5.days.from_now, due_at_overridden: true, title: "1 student")
other.assignment_override_students.create!(user: s2)
puts "OVV_FIXTURES=" + JSON.generate(course: course.id, asg: asg.id, sec: sec.id, s1: s1.id, s2: s2.id, adhoc: adhoc.id, other: other.id,
                                     teacher: teacher.pseudonym.id)
