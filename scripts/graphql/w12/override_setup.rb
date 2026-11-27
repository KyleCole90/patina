# frozen_string_literal: true
# Twin fixtures for SetOverrideScore (wave 12 graphql-writes).
require "json"
tag = "w12os_#{Time.now.to_i}_#{rand(100_000)}"
root = Account.default
root.enable_feature!(:final_grades_override)

def twin(root, tag, side)
  mk = lambda do |n|
    u = User.create!(name: n, short_name: n, sortable_name: n)
    [u, u.pseudonyms.create!(unique_id: "#{tag}_#{n}_#{side}@example.com", account: root)]
  end
  teacher, tp = mk.call("teacher")
  student, sp = mk.call("student")
  s2, = mk.call("student2")
  course = root.courses.create!(name: "OS #{side}", workflow_state: "available")
  course.enable_feature!(:final_grades_override)
  course.allow_final_grade_override = true
  course.grading_standard_enabled = true
  course.save!
  course.enroll_teacher(teacher, enrollment_state: "active")
  e1 = course.enroll_student(student, enrollment_state: "active")
  sec = course.course_sections.create!(name: "S2")
  e1b = course.enroll_student(student, section: sec, allow_multiple_enrollments: true, enrollment_state: "active")
  e2 = course.enroll_student(s2, enrollment_state: "active")
  a = course.assignments.create!(title: "A", points_possible: 10, submission_types: "online_text_entry")
  a.grade_student(student, grade: 8.9, grader: teacher)
  a.grade_student(s2, grade: 7, grader: teacher)
  [e1, e1b, e2].each { |e| e.reload.find_score || raise("no score for #{e.id}") }
  e2.find_score.update!(override_score: 80.0)
  {
    "teacher_pid" => tp.id, "student_pid" => sp.id, "teacher_id" => teacher.id,
    "course_id" => course.id, "e1_id" => e1.id, "e1b_id" => e1b.id, "e2_id" => e2.id,
    "since" => Time.now.utc.iso8601(6)
  }
end

puts JSON.generate("rails" => twin(root, tag, "r"), "rust" => twin(root, tag, "u"))
