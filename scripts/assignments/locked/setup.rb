# frozen_string_literal: true
# Fixtures for the assignments#show locked (A2 student) parity gate.
require "json"

account = Account.default
def login_for(account, name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(account:, unique_id: "lk_#{u.id}_#{rand(100_000)}@example.com",
                           password: "password123", password_confirmation: "password123")
  [u, p]
end

course = account.courses.create!(name: "Locked A2", workflow_state: "available")
course.enable_feature!(:assignments_2_student)
teacher, tp = login_for(account, "LK Teacher")
student, sp = login_for(account, "LK Student")
other, op = login_for(account, "LK Other Student")
outsider, xp = login_for(account, "LK Outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
course.enroll_student(other, enrollment_state: "active")

mk = ->(name, **dates) { course.assignments.create!(name:, points_possible: 10, submission_types: "online_text_entry", **dates) }
past = mk.("past locked", due_at: 5.days.ago, unlock_at: 10.days.ago, lock_at: 3.days.ago)
future = mk.("future locked", due_at: 5.days.from_now, unlock_at: 3.days.from_now, lock_at: 10.days.from_now)
open_a = mk.("open", due_at: 5.days.from_now)
over = mk.("override locked", due_at: 5.days.from_now)
ov = over.assignment_overrides.create!(unlock_at: 2.days.from_now, unlock_at_overridden: true)
ov.assignment_override_students.create!(user: student)

puts "LK_FIXTURES=" + JSON.generate(course: course.id, teacher: tp.id, student: sp.id, other: op.id,
                                    outsider: xp.id, past: past.id, future: future.id,
                                    open: open_a.id, over: over.id)
