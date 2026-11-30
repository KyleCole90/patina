# frozen_string_literal: true
# Gate 1 fixtures for POST /api/v1/groups/:id/memberships with members[] on a
# differentiation tag that has an active assignment override: twin courses,
# each with a tag, an override-only assignment with a due date, an anonymous
# one on a second tag, two students, one already tagged, and a teacher.
require "json"
root = Account.default
root.settings[:allow_assign_to_differentiation_tags] = { value: true }
root.save!
out = {}
%w[rails rust].each do |side|
  mk = ->(n) { u = User.create!(name: n); u.pseudonyms.create!(unique_id: "dt#{rand(10**9)}@example.com", account: root); u }
  c = Course.create!(name: "DiffTag", account: root, workflow_state: "available")
  t = mk.("DT Teacher"); c.enroll_teacher(t, enrollment_state: "active")
  s1 = mk.("DT One"); s2 = mk.("DT Two"); s3 = mk.("DT Three")
  [s1, s2, s3].each { |s| c.enroll_student(s, enrollment_state: "active") }
  cat = c.group_categories.create!(name: "Tags", non_collaborative: true)
  g = c.groups.create!(name: "Tag", group_category: cat, non_collaborative: true)
  g2 = c.groups.create!(name: "Anon Tag", group_category: cat, non_collaborative: true)
  g.add_user(s3)
  a = c.assignments.create!(title: "Tagged", due_at: 3.days.from_now.change(usec: 0), only_visible_to_overrides: true, workflow_state: "published")
  o = a.assignment_overrides.create!(set: g, due_at: 5.days.from_now.change(usec: 0), due_at_overridden: true)
  an = c.assignments.create!(title: "Anon", anonymous_grading: true, only_visible_to_overrides: true, workflow_state: "published")
  an.assignment_overrides.create!(set: g2)
  out[side] = { course: c.id, group: g.id, anon_group: g2.id, assignment: a.id, students: [s1.id, s2.id, s3.id],
                teacher: t.pseudonyms.first.id, student: s1.pseudonyms.first.id }
end
puts JSON.generate(out)
