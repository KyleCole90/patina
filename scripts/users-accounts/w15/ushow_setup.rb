# frozen_string_literal: true
# users#show for a student in an unpublished course (people/users_spec "logins").
require_relative "_reset"
admin = User.create!(name: "Admin")
ap = admin.pseudonyms.create!(account: Account.default, unique_id: "admin@example.com", password: "asdfasdf", password_confirmation: "asdfasdf")
Account.site_admin.account_users.create!(user: admin)
u = User.create!
c = Course.create!(name: "Unnamed Course", account: Account.default)
e = c.enroll_student(u)
es = e.enrollment_state
puts({ admin: ap.id, u: u.id, e: [e.workflow_state, c.workflow_state, es&.state, es&.state_is_current] }.to_json)
