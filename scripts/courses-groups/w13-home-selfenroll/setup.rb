# frozen_string_literal: true
# Gate 1 fixtures for courses#show with self-enrollment on.
require "json"
root = Account.default
root.settings[:self_enrollment] = "any"
root.save!
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("SE Home Teacher"); selfie = mk.("SE Home Self"); plain = mk.("SE Home Plain"); inv = mk.("SE Home Invited")
open = Course.create!(name: "SE Home Open", account: root); open.offer!
open.update!(self_enrollment: true, open_enrollment: true)
closed = Course.create!(name: "SE Home Closed", account: root); closed.offer!
closed.update!(self_enrollment: true)
[open, closed].each do |c|
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(selfie, enrollment_state: "active", self_enrolled: true)
  c.enroll_student(plain, enrollment_state: "active")
  c.enroll_student(inv)
end
admin = mk.("SE Home Admin")
root.account_users.create!(user: admin)
puts JSON.generate(admin: admin.pseudonyms.first.id, open: open.id, closed: closed.id, teacher: t.pseudonyms.first.id, selfie: selfie.pseudonyms.first.id,
                   plain: plain.pseudonyms.first.id, invited: inv.pseudonyms.first.id)
