# frozen_string_literal: true
# Twin courses: an ADHOC override's students change on an only-visible-to-overrides
# assignment while the course has graded work (scores are recomputed).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
def mk(name, key, tag)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "ovr_#{key}_#{tag}@example.com", account: Account.default)
  u
end
teacher = mk("OVR Teacher", "t", tag)
s1 = mk("OVR One", "s1", tag)
s2 = mk("OVR Two", "s2", tag)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "OVR", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  [s1, s2].each { |s| course.enroll_student(s, enrollment_state: "active") }
  asg = course.assignments.create!(title: "OVR Target", points_possible: 10, workflow_state: "published", only_visible_to_overrides: true)
  ov = asg.assignment_overrides.create!(due_at: 3.days.from_now.change(min: 0, sec: 0), due_at_overridden: true)
  ov.assignment_override_students.create!(user: s1)
  other = course.assignments.create!(title: "OVR Other", points_possible: 10, workflow_state: "published")
  other.grade_student(s1, grade: 10, grader: teacher)
  other.grade_student(s2, grade: 10, grader: teacher)
  out[side] = { course: course.id, asg: asg.id, ov: ov.id, other: other.id, group: asg.assignment_group_id, teacher: teacher.pseudonym.id,
                teacher_user: teacher.id, s1_user: s1.id, s2_user: s2.id }
end
puts "FIXTURES=" + JSON.generate(out)
