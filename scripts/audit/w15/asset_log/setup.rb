# frozen_string_literal: true
# Twin courses for the asset-access logs that used to be written before a
# fallback: assignments#show (unassign_item override falls back) and
# courses#users on a token request with page=0 (falls back).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "AL Teacher")
teacher.pseudonyms.create!(unique_id: "al_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "AL Student")
student.pseudonyms.create!(unique_id: "al_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "AL", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  plain = course.assignments.create!(title: "plain", points_possible: 5)
  odd = course.assignments.create!(title: "odd", points_possible: 5)
  odd.assignment_overrides.create!(set: course.default_section, unassign_item: true)
  out[side] = { course: course.id, plain: plain.id, odd: odd.id, sec0: course.default_section.id, rog: course.root_outcome_group.id, teacher: teacher.pseudonym.id,
                student: student.pseudonym.id, token: teacher.access_tokens.create!(purpose: "al").full_token }
end
puts "FIXTURES=" + JSON.generate(out)
