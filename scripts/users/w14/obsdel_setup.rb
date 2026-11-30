# frozen_string_literal: true
# DELETE /api/v1/users/:id/observees/:id when the link made observer enrollments.
require_relative "_reset"
root = Account.default
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  [u, p]
end
parent, pp = mk.call("Pa Rent")
admin, ap = mk.call("Ad Min")
root.account_users.create!(user: admin)
s1, _ = mk.call("Stu One")
s2, _ = mk.call("Stu Two")
c1 = Course.create!(name: "Created Course", account: root)
c2 = Course.create!(name: "Live Course", account: root, workflow_state: "available")
sub = root.sub_accounts.create!(name: "Sub")
c3 = Course.create!(name: "Sub Course", account: sub, workflow_state: "available")
c3.enroll_student(s1, enrollment_state: "active")
c1.enroll_user(s1)
c2.enroll_student(s1, enrollment_state: "active")
c2.enroll_student(s2, enrollment_state: "active")
UserObservationLink.create_or_restore(student: s1, observer: parent, root_account: root)
UserObservationLink.create_or_restore(student: s2, observer: parent, root_account: root)
Setting.set("w14_marker", Time.now.utc.to_f.to_s)
puts({ parent: [parent.id, pp.id], admin: ap.id, s1: s1.id, s2: s2.id }.to_json)
