# frozen_string_literal: true
require "json"

account = Account.default
teacher = User.create!(name: "T6 Teacher")
t_p = teacher.pseudonyms.create!(unique_id: "t6-teacher@example.com", password: "password", password_confirmation: "password", account: account)
s1 = User.create!(name: "T6 Student 1", short_name: "Stu One")
s1_p = s1.pseudonyms.create!(unique_id: "t6-s1@example.com", password: "password", password_confirmation: "password", account: account)
s2 = User.create!(name: "T6 Student 2", short_name: "Stu Two")
s2_p = s2.pseudonyms.create!(unique_id: "t6-s2@example.com", password: "password", password_confirmation: "password", account: account)

course = Course.create!(name: "T6 CR Course", account: account, root_account: account, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")

other_course = Course.create!(name: "T6 Other", account: account, root_account: account, workflow_state: "available")
other_asg = other_course.assignments.create!(title: "Other Asg", points_possible: 10, workflow_state: "published")

trig = course.assignments.create!(title: "Trigger", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
a1 = course.assignments.create!(title: "Follow 1", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")
a2 = course.assignments.create!(title: "Follow 2", points_possible: 20, workflow_state: "published", submission_types: "online_text_entry")
a3 = course.assignments.create!(title: "Follow 3", points_possible: 10, workflow_state: "published", submission_types: "online_text_entry")

trig.grade_student(s1, score: 9, grader: teacher)
trig.grade_student(s2, score: 5, grader: teacher)
a1.grade_student(s1, score: 10, grader: teacher)

puts({
  course: course.id, trig: trig.id, a1: a1.id, a2: a2.id, a3: a3.id, other_asg: other_asg.id,
  s1: s1.id, s2: s2.id, teacher_pid: t_p.id, student1_pid: s1_p.id
}.to_json)
