# frozen_string_literal: true
# POST /courses/:id/invite_users
require_relative "_reset"
require_relative "_changes"
root = Account.default
root.settings[:open_registration] = true
root.save!
t = User.create!(name: "Tea Cher", workflow_state: "registered")
tp = t.pseudonyms.create!(account: root, unique_id: "tea@example.com")
c = Course.create!(name: "C", account: root, workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
stu = User.create!(name: "Stu Dent", workflow_state: "registered")
sp = stu.pseudonyms.create!(account: root, unique_id: "stu@example.com")
c.enroll_student(stu, enrollment_state: "active")
old = User.create!(name: "Old Person", workflow_state: "registered")
old.pseudonyms.create!(account: root, unique_id: "old@example.com")
old.communication_channels.create!(path: "old@example.com", path_type: "email").confirm!
W14Changes.mark
puts({ teacher: tp.id, student: sp.id, course: c.id }.to_json)
