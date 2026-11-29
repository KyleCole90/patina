# frozen_string_literal: true
# Gate 1 fixtures for group category create/update with split_group_count:
# twin courses (one per server), with no students, with one, and with a
# concluded one. ARGV[0]: kind.
require "json"
root = Account.default
kind = ARGV[0]
mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "#{n.parameterize}#{rand(10**8)}@example.com", account: root); u }
out = {}
%w[rails rust].each do |side|
  c = Course.create!(name: "Split #{kind}", account: root)
  c.offer!
  t = mk.("Split Teacher")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(mk.("Split Student"), enrollment_state: "active") if kind == "student"
  c.enroll_student(mk.("Split Done"), enrollment_state: "active").complete! if kind == "concluded"
  cat = c.group_categories.create!(name: "Existing")
  cat.groups.create!(name: "Existing 1", context: c)
  out[side] = { course: c.id, teacher: t.pseudonyms.first.id, category: cat.id }
end
puts JSON.generate(out)
