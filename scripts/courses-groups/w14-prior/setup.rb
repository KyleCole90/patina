# frozen_string_literal: true
# Gate 1 fixtures for context#prior_users with prior enrollments: a
# concluded course with students (one scored, one with two prior roles),
# a TA, an observer, a test student and an active student; a course with
# 21 prior users; and an active student who must be refused.
require "json"
root = Account.default
tag = rand(10**8)
mk = lambda do |n, email: true|
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "prior#{tag}#{n.parameterize}@example.com", account: root)
  u.communication_channels.create!(path: "prior#{tag}#{n.parameterize}@example.com", path_type: "email") { |c| c.workflow_state = "active" } if email
  u
end
c = Course.create!(name: "Prior", account: root, workflow_state: "available")
t = mk.("Prior Teacher")
c.enroll_teacher(t, enrollment_state: "active")
a = mk.("Ann Zed"); b = mk.("Bob Young", email: false); ta = mk.("Tara Assistant"); o = mk.("Olga Observer"); both = mk.("Bea Both")
now_active = mk.("Cal Current")
ea = c.enroll_student(a, enrollment_state: "completed")
c.enroll_student(b, enrollment_state: "completed")
c.enroll_ta(ta, enrollment_state: "completed")
c.enroll_user(o, "ObserverEnrollment", enrollment_state: "completed")
c.enroll_ta(both, enrollment_state: "completed")
c.enroll_student(both, enrollment_state: "completed", allow_multiple_enrollments: true, section: c.course_sections.create!(name: "S2"))
c.enroll_student(now_active, enrollment_state: "active")
fake = c.student_view_student
Enrollment.where(user_id: fake.id, course_id: c.id).update_all(workflow_state: "completed")
Score.where(enrollment_id: ea.id, course_score: true).first_or_create!.update!(final_score: 87.5, current_score: 87.5)
big = Course.create!(name: "Prior Big", account: root, workflow_state: "available")
big.enroll_teacher(t, enrollment_state: "active")
21.times { |i| big.enroll_student(mk.("Big #{i}", email: false), enrollment_state: "completed") }
puts JSON.generate(course: c.id, big: big.id, teacher: t.pseudonyms.first.id, student: now_active.pseudonyms.first.id)
