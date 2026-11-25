# Seeds canvas_test_$SLOT for gate 1 of the final grade override serializer
# paths and prints JSON with ids and tokens.
require "json"
tag = "fgo#{Time.now.to_i}#{rand(1000)}"
root = Account.default
b = DeveloperKey.default.developer_key_account_bindings.find_or_initialize_by(account: root)
b.update!(workflow_state: "on")
def mk(root, tag, name)
  u = User.create!(name:, short_name: name, workflow_state: "registered")
  root.pseudonyms.create!(user: u, unique_id: "#{tag}_#{name}")
  [u, u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token]
end
teacher, ttok = mk(root, tag, "teach")
student, stok = mk(root, tag, "stud")
outsider, otok = mk(root, tag, "out")
out = { teacher_tok: ttok, student_tok: stok, outsider_tok: otok }
# on: flag on + setting; off: setting only; std: grading standard on
[[:on, true, true], [:off, false, true], [:plain, true, false]].each do |key, flag, std|
  c = Course.create!(account: root, name: "FGO #{key}", workflow_state: "available")
  c.allow_final_grade_override = "true"
  c.grading_standard_enabled = std
  c.save!
  c.enable_feature!(:final_grades_override) if flag
  c.enroll_teacher(teacher, enrollment_state: "active")
  e = c.enroll_student(student, enrollment_state: "active")
  a = c.assignments.create!(title: "A", points_possible: 10)
  a.grade_student(student, grade: 7, grader: teacher)
  e.find_score(course_score: true).update!(override_score: 91.5)
  out[key] = c.id
end
puts "SEED#{out.to_json}"
