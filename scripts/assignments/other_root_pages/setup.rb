# frozen_string_literal: true
# Fixtures for assignments#new and #edit on a course under another root account
# (the request's domain root stays Account.default), like `account_model` specs.
require "json"

tag = "#{Process.pid}_#{rand(100_000)}"
root = Account.create!(name: "ORP root #{tag}")
root.set_feature_flag!("post_grades", "on")
root.settings[:sis_default_grade_export] = { locked: false, value: true }
root.save!
teacher = User.create!(name: "ORP Teacher")
teacher.pseudonyms.create!(unique_id: "orp_t_#{tag}@example.com", account: Account.default)
course = root.courses.create!(name: "ORP Course", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
asg = course.assignments.create!(title: "ORP", points_possible: 94, workflow_state: "published")
puts "ORP_FIXTURES=" + JSON.generate(teacher: teacher.pseudonym.id, course: course.id, asg: asg.id)
