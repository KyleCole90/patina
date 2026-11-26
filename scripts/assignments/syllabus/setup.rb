# frozen_string_literal: true
# Fixtures for the assignments#syllabus parity gate.
require "json"

account = Account.default
def login_for(account, name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(account:, unique_id: "sy_#{u.id}_#{rand(100_000)}@example.com",
                           password: "password123", password_confirmation: "password123")
  [u, p]
end

mkc = lambda do |name|
  c = account.courses.create!(name:, workflow_state: "available")
  c
end
plain = mkc.("Syllabus Plain")
weighted = mkc.("Syllabus Weighted")
weighted.update!(group_weighting_scheme: "percent", syllabus_body: "<p>Read <strong>this</strong></p>")
weighted.assignment_groups.create!(name: "Homework", group_weight: 40, position: 1)
weighted.assignment_groups.create!(name: "Exams", group_weight: 33.5, position: 2)
nosum = mkc.("Syllabus No Summary")
nosum.syllabus_course_summary = false
nosum.syllabus_body = "plain text body"
nosum.save!
complex = mkc.("Syllabus Complex")
complex.update!(syllabus_body: %(<p><a href="https://example.com/x">x</a> &amp; y</p>))

teacher, tp = login_for(account, "SY Teacher")
student, sp = login_for(account, "SY Student")
outsider, xp = login_for(account, "SY Outsider")
[plain, weighted, nosum, complex].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
  c.assignments.create!(title: "A1", points_possible: 10, due_at: 2.days.from_now)
end

puts "SY_FIXTURES=" + JSON.generate(courses: { plain: plain.id, weighted: weighted.id, nosum: nosum.id, complex: complex.id },
                                    teacher: tp.id, student: sp.id, outsider: xp.id)
