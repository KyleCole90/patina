# frozen_string_literal: true
require "json"

account = Account.default
teacher = User.create!(name: "T3 Teacher")
t_p = teacher.pseudonyms.create!(unique_id: "t3-teacher@example.com", password: "password", password_confirmation: "password", account: account)
s1 = User.create!(name: "T3 Student 1")
s1_p = s1.pseudonyms.create!(unique_id: "t3-s1@example.com", password: "password", password_confirmation: "password", account: account)
s2 = User.create!(name: "T3 Student 2")
s2_p = s2.pseudonyms.create!(unique_id: "t3-s2@example.com", password: "password", password_confirmation: "password", account: account)

course = Course.create!(name: "T3 SLM Course", account: account, root_account: account, workflow_state: "available")
sec1 = course.course_sections.create!(name: "Sec A")
sec2 = course.course_sections.create!(name: "Sec B")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active", section: sec1)
course.enroll_student(s2, enrollment_state: "active", section: sec2)

mod = course.context_modules.create!(name: "SLM Mod", position: 1, workflow_state: "active")
a1 = course.assignments.create!(title: "SLM HW1", points_possible: 10, due_at: 2.days.from_now.change(usec: 0), workflow_state: "published", submission_types: "online_text_entry")
a2 = course.assignments.create!(title: "SLM HW2", points_possible: 20, due_at: 4.days.from_now.change(usec: 0), workflow_state: "published", submission_types: "online_text_entry")
mod.add_item(type: "assignment", id: a1.id)
mod.add_item(type: "assignment", id: a2.id)
a1.grade_student(s1, score: 8, grader: teacher)
a1.grade_student(s2, score: 10, grader: teacher)

puts({
  course: course.id, mod: mod.id, sec1: sec1.id, sec2: sec2.id,
  a1: a1.id, a2: a2.id, s1: s1.id, s2: s2.id,
  teacher_pid: t_p.id, student1_pid: s1_p.id
}.to_json)
