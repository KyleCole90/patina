# frozen_string_literal: true
# Gate 1 fixtures for PUT /api/v1/courses/:id/settings with homeroom params:
# twin courses in a K-5 sub-account (conditional release on), a teacher, and
# a student who must be refused.
require "json"
root = Account.default
out = {}
%w[rails rust].each do |side|
  sub = root.sub_accounts.create!(name: "K5 set #{side} #{rand(10**6)}")
  sub.settings[:enable_as_k5_account] = { value: true }
  sub.save!
  t = User.create!(name: "Set Teacher"); t.pseudonyms.create!(unique_id: "sett#{rand(10**9)}@example.com", account: root)
  st = User.create!(name: "Set Student"); st.pseudonyms.create!(unique_id: "sets#{rand(10**9)}@example.com", account: root)
  c = Course.create!(name: "Set", account: sub, workflow_state: "available")
  c.conditional_release = true
  c.save!
  home = Course.create!(name: "Home", account: sub, workflow_state: "available", homeroom_course: true)
  c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(st, enrollment_state: "active")
  out[side] = { course: c.id, home: home.id, teacher: t.pseudonyms.first.id, student: st.pseudonyms.first.id }
end
puts JSON.generate(out)
