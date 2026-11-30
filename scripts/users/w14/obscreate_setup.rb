# frozen_string_literal: true
# POST /api/v1/users/:id/observees (pairing code) when the student has enrollments.
require_relative "_reset"
require_relative "_changes"
root = Account.default
mk = lambda do |name|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  [u, p]
end
parent, pp = mk.call("Pa Rent")
kid, _ = mk.call("Kid One")
teacher, _ = mk.call("Tea Cher")
sub = root.sub_accounts.create!(name: "Sub")
c1 = Course.create!(name: "Live", account: root, workflow_state: "available")
c2 = Course.create!(name: "Sub Live", account: sub, workflow_state: "available")
c3 = Course.create!(name: "Unpublished", account: root)
c1.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_student(kid, enrollment_state: "active")
kid2, _ = mk.call("Kid Two")
c2.enroll_student(kid2, enrollment_state: "active")
c1.enroll_student(kid2, enrollment_state: "active")
c3.enroll_student(kid)
code = kid.generate_observer_pairing_code.code
code2 = kid2.generate_observer_pairing_code.code
W14Changes.mark
puts({ parent: [parent.id, pp.id], code:, code2: }.to_json)
