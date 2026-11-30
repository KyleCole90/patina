# frozen_string_literal: true
# Gate 1 fixtures for DELETE /api/v1/courses/:id?event=conclude on a course
# with assignments and no grading scheme (Account.default has none): twin
# courses, each with letter grade, GPA (one deleted), points and schemed
# letter grade assignments; a teacher and a student who must be refused.
require "json"
root = Account.default
raise "root has a grading standard" if root.grading_standard_id
out = {}
%w[rails rust].each do |side|
  t = User.create!(name: "Conc Teacher"); t.pseudonyms.create!(unique_id: "conct#{rand(10**9)}@example.com", account: root)
  st = User.create!(name: "Conc Student"); st.pseudonyms.create!(unique_id: "concs#{rand(10**9)}@example.com", account: root)
  c = Course.create!(name: "Conclude", account: root, workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active"); c.enroll_student(st, enrollment_state: "active")
  gs = c.grading_standards.create!(title: "Mine", data: { "A" => 0.9, "F" => 0 })
  a = [
    c.assignments.create!(title: "letter", grading_type: "letter_grade"),
    c.assignments.create!(title: "gpa", grading_type: "gpa_scale"),
    c.assignments.create!(title: "gpa deleted", grading_type: "gpa_scale").tap(&:destroy),
    c.assignments.create!(title: "points", grading_type: "points"),
    c.assignments.create!(title: "schemed", grading_type: "letter_grade", grading_standard: gs),
  ]
  Assignment.where(id: a.map(&:id)).update_all(updated_at: Time.utc(2001, 1, 1))
  out[side] = { course: c.id, assignments: a.map(&:id), teacher: t.pseudonyms.first.id, student: st.pseudonyms.first.id }
end
puts JSON.generate(out)
