# frozen_string_literal: true
# Gate 1 fixture for GET /image.jpg (no route): a teacher in a course.
require "json"
root = Account.default
u = User.create!(name: "img teacher", workflow_state: "registered")
p = u.pseudonyms.create!(unique_id: "img#{u.id}@example.com", account: root)
c = Course.create!(name: "img course", account: root, workflow_state: "available")
c.enroll_teacher(u, enrollment_state: "active")
puts({ p: p.id }.to_json)
