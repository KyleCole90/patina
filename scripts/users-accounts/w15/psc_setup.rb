# frozen_string_literal: true
# The user page's Add Login modal: POST /users/:id/pseudonyms (JSON).
require_relative "_reset"
root = Account.default
admin = User.create!(name: "Admin", workflow_state: "registered")
ap = admin.pseudonyms.create!(account: root, unique_id: "admin@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
root.account_users.create!(user: admin)
stu = User.create!(name: "Student", workflow_state: "registered")
sp = stu.pseudonyms.create!(account: root, unique_id: "stu@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
other = User.create!(name: "Other", workflow_state: "registered")
other.pseudonyms.create!(account: root, unique_id: "other@example.com")
puts({ admin: ap.id, stu: sp.id, stu_user: stu.id, other_user: other.id, root: root.id }.to_json)
