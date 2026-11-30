# frozen_string_literal: true
# courses#users invalid page, GET /profile/<no route>.
require_relative "_reset"
root = Account.default
c = Course.create!(name: "C", account: root, workflow_state: "available")
t = User.create!(name: "Teach", workflow_state: "registered")
tp = t.pseudonyms.create!(account: root, unique_id: "t@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
c.enroll_teacher(t, enrollment_state: "active")
s = User.create!(name: "Outsider", workflow_state: "registered")
sp = s.pseudonyms.create!(account: root, unique_id: "s@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
puts({ t: tp.id, s: sp.id, c: c.id }.to_json)
