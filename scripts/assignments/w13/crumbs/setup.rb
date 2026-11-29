# frozen_string_literal: true
# One course (shared by both "twins") for the breadcrumbs on every assignments page.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "CRB Teacher")
teacher.pseudonyms.create!(unique_id: "crb_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "CRB Student")
student.pseudonyms.create!(unique_id: "crb_s_#{tag}@example.com", account: Account.default)
course = Account.default.courses.create!(name: "CRB", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
asg = course.assignments.create!(title: "CRB Essay", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
pr = course.assignments.create!(title: "CRB Peer", points_possible: 10, submission_types: "online_text_entry", peer_reviews: true, workflow_state: "published")
mod = course.assignments.create!(title: "CRB Moderated", points_possible: 10, submission_types: "online_text_entry", moderated_grading: true,
                                 grader_count: 1, final_grader: teacher, workflow_state: "published")
ids = { course: course.id, asg: asg.id, pr: pr.id, mod: mod.id, teacher: teacher.pseudonym.id, student: student.pseudonym.id, student_user: student.id }
puts "FIXTURES=" + JSON.generate(rails: ids, rust: ids)
