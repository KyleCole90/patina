# frozen_string_literal: true
# users#api_show on users merged away (and a circular merge).
require_relative "_reset"
root = Account.default
mk = lambda do |name, login|
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: login, password: "asdfasdf", password_confirmation: "asdfasdf")
  [u, p]
end
sa, sap = mk.call("Site Admin Person", "sa@example.com")
Account.site_admin.account_users.create!(user: sa)
ra, rap = mk.call("Root Admin", "ra@example.com")
root.account_users.create!(user: ra)
nobody, np = mk.call("Nobody", "nobody@example.com")
c = Course.create!(name: "C", account: root, workflow_state: "available")
a, _ = mk.call("Merged Away", "a@example.com")
c.enroll_student(a, enrollment_state: "active")
b = User.create!(name: "Target B")
UserMerge.from(a).into(b)
x, _ = mk.call("Circle X", "x@example.com")
y = User.create!(name: "Circle Y")
UserMerge.from(x).into(y)
UserMerge.from(y).into(x)
lone = User.create!(name: "Lone")
lone2 = User.create!(name: "Lone2")
UserMerge.from(lone).into(lone2)
puts({ sa: sap.id, ra: rap.id, nobody: np.id, a: a.id, b: b.id, x: x.id, y: y.id, lone: lone.id }.to_json)
