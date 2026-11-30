# frozen_string_literal: true
# Gate 1 fixtures for student view on the course home and roster, and the
# K-5 subject home with ?embed and with nobody logged in.
require "json"
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("SV Teacher"); s = mk.("SV Student")
c = Course.create!(name: "SV Course", account: root); c.offer!
c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
c.student_view_student
k5 = Account.create!(name: "K5 Sub", parent_account: root)
k5.settings[:enable_as_k5_account] = { value: true }
k5.save!
kc = Course.create!(name: "K5 Subject", account: k5, is_public: true); kc.offer!
kc.enroll_teacher(t, enrollment_state: "active"); kc.enroll_student(s, enrollment_state: "active")
puts JSON.generate(course: c.id, k5: kc.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id)
