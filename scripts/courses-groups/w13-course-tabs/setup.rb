# frozen_string_literal: true
# Gate 1 fixtures for course_json include[]=tabs.
require "json"
root = Account.default
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
t = mk.("Tabs Teacher"); s = mk.("Tabs Student")
c1 = Course.create!(name: "Tabs One", account: root); c1.offer!
c2 = Course.create!(name: "Tabs Two", account: root); c2.offer!
c2.update!(tab_configuration: [{ "id" => 6, "hidden" => true }])
[c1, c2].each { |c| c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(s, enrollment_state: "active") }
puts JSON.generate(c1: c1.id, c2: c2.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id)
