# frozen_string_literal: true
# cp12 fixup: a course page set with crumbs and a rubric (GETs only).
require "json"
root = Account.default
tag = "cp12esc_#{Time.now.to_i}_#{rand(100_000)}"
t = User.create!(name: "teacher esc")
tp = t.pseudonyms.create!(unique_id: "#{tag}_t@example.com", account: root)
c = root.courses.create!(name: "ESC course/one", workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
r = Rubric.create!(context: c, title: "R/1", data: [{ points: 5, description: "C1", id: "c1", ratings: [{ points: 5, description: "A", id: "r1" }, { points: 0, description: "B", id: "r2" }] }])
RubricAssociation.create!(rubric: r, context: c, association_object: c, purpose: "bookmark")
a = c.assignments.create!(title: "A/one")
puts({ t: tp.id, c: c.id, r: r.id, a: a.id }.to_json)
