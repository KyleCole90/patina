# frozen_string_literal: true
# Twin courses for PUT /api/v1/courses/:id/assignments/overrides (batch_update).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "OBU Teacher")
teacher.pseudonyms.create!(unique_id: "obu_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "OBU Student")
student.pseudonyms.create!(unique_id: "obu_s_#{tag}@example.com", account: Account.default)
t0 = 3.days.from_now.change(min: 0, sec: 0)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "OBU", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  a = course.assignments.create!(title: "OBU A", points_possible: 5, workflow_state: "published")
  b = course.assignments.create!(title: "OBU B", points_possible: 5, workflow_state: "published")
  c = course.assignments.create!(title: "OBU C", points_possible: 5, workflow_state: "published")
  mk = ->(asg, name) { asg.assignment_overrides.create!(set: course.course_sections.create!(name:), due_at: t0, due_at_overridden: true) }
  a1 = mk.(a, "S a1"); a2 = mk.(a, "S a2"); b1 = mk.(b, "S b1"); b2 = mk.(b, "S b2"); c1 = mk.(c, "S c1")
  a3 = a.assignment_overrides.create!(due_at: t0, due_at_overridden: true)
  a3.assignment_override_students.create!(user: student)
  c.destroy!
  b2.destroy!
  out[side] = { course: course.id, a: a.id, b: b.id, c: c.id, a1: a1.id, a3: a3.id, a2: a2.id, b1: b1.id, b2: b2.id, c1: c1.id,
                sa1: a1.set_id, sa2: a2.set_id, sb1: b1.set_id, sb2: b2.set_id, sc1: c1.set_id, group: a.assignment_group_id,
                dsec: course.default_section.id, teacher: teacher.pseudonym.id, student: student.pseudonym.id }
end
puts "FIXTURES=" + JSON.generate(out)
