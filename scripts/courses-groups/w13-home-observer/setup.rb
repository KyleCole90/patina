# frozen_string_literal: true
# Gate 1 fixtures for courses#show for observers with and without an observee.
require "json"
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
out = {}
%w[modules feed].each do |view|
  c = Course.create!(name: "Obs #{view}", account: root, default_view: view); c.offer!
  t = mk.("Obs Teacher"); s = mk.("Obs Student"); lone = mk.("Obs Lone"); par = mk.("Obs Parent")
  c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active")
  c.enroll_user(lone, "ObserverEnrollment", enrollment_state: "active")
  c.enroll_user(par, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s.id)
  m = c.context_modules.create!(name: "Module A")
  m.add_item(type: "assignment", id: c.assignments.create!(title: "hw").id)
  out[view] = { course: c.id, lone: lone.pseudonyms.first.id, parent: par.pseudonyms.first.id }
end
puts JSON.generate(out)
