# frozen_string_literal: true
# Gate 1 fixture for POST /courses/:id/copy: a course its teacher may copy.
require "json"
root = Account.default
root.settings[:teachers_can_create_courses] = true
root.save!
t = User.create!(name: "Copy Teacher")
p = t.pseudonyms.create!(unique_id: "copy#{rand(10**8)}@example.com", account: root)
c = Course.create!(account: root, name: "Copy 101", workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
puts JSON.generate(course: c.id, teacher: p.id)
