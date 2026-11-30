# frozen_string_literal: true
# Gate 1 fixtures for courses#update from the whole course settings form:
# twin courses with a teacher. ARGV[0] "scheme" gives the course a grading
# scheme and teacher-and-student wiki editing.
require "json"
root = Account.default
out = {}
%w[rails rust].each do |side|
  t = User.create!(name: "Form Teacher")
  t.pseudonyms.create!(unique_id: "sf#{rand(10**9)}@example.com", account: root)
  c = Course.create!(name: "Form", account: root, workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active")
  if ARGV[0] == "scheme"
    gs = c.grading_standards.create!(title: "Mine", data: { "A" => 0.9, "F" => 0 })
    c.update!(grading_standard: gs, default_wiki_editing_roles: "teachers,students")
  end
  out[side] = { course: c.id, teacher: t.pseudonyms.first.id }
end
puts JSON.generate(out)
