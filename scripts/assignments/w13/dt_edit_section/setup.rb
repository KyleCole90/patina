# frozen_string_literal: true
# Twin courses: graded discussion topic with a section override (discussion_topics#edit ASSIGNMENT_OVERRIDES).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "DES Teacher")
teacher.pseudonyms.create!(unique_id: "des_t_#{tag}@example.com", account: Account.default)
out = {}
t0 = 1.day.from_now.change(min: 0, sec: 0)
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "DES", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  sec = course.course_sections.create!(name: "Section B")
  sec2 = course.course_sections.create!(name: "Section Gone")
  student = User.create!(name: "DES Student #{side}")
  course.enroll_student(student, section: sec, enrollment_state: "active")
  asg = course.assignments.create!(title: "Graded DES", points_possible: 10)
  topic = course.discussion_topics.create!(title: "Graded DES", message: "<p>hi</p>", assignment: asg, user: teacher)
  o = asg.assignment_overrides.create!(set: sec, due_at: t0 + 2.days, due_at_overridden: true)
  o2 = asg.assignment_overrides.create!(set: sec2, due_at: t0 + 4.days, due_at_overridden: true)
  sec2.destroy
  topic2 = course.discussion_topics.create!(title: "Ungraded DES", message: "<p>x</p>", user: teacher)
  o3 = topic2.assignment_overrides.create!(set: sec, unlock_at: t0, unlock_at_overridden: true)
  out[side] = { course: course.id, topic: topic.id, topic2: topic2.id, asg: asg.id, sec: sec.id, sec2: sec2.id, ov: o.id, ov2: o2.id, ov3: o3.id,
                teacher: teacher.pseudonym.id, group: asg.assignment_group_id, dsec: course.default_section.id, teacher_user: teacher.id, student_user: student.id }
end
puts "FIXTURES=" + JSON.generate(out)
