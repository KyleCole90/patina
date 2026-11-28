# frozen_string_literal: true
# Fixture for grade_change override events in a course with a custom grading standard (wave 12).
require "json"
root = Account.default
def mk(name)
  u = User.create!(name:)
  p = u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account: Account.default)
  [u, p]
end
teacher, teacher_p = mk("AG Teacher")
student, student_p = mk("AG Student")
student2, = mk("AG Student2")
course = root.courses.create!(name: "AG Custom Scheme")
course.offer!
course.enable_feature!(:final_grades_override)
course.update!(allow_final_grade_override: true)
gs = course.grading_standards.create!(title: "Custom", data: { "Great" => 0.9, "Fine" => 0.6, "Poor" => 0.0 })
course.update!(grading_standard: gs)
course.enroll_user(teacher, "TeacherEnrollment", enrollment_state: "active")
[[student, 92.5], [student2, 61.0]].each do |stu, sc|
  enr = course.enroll_user(stu, "StudentEnrollment", enrollment_state: "active")
  score = enr.scores.find_by(course_score: true) || enr.scores.create!(course_score: true, workflow_state: "active")
  score.update!(override_score: sc)
  ov = Auditors::GradeChange::OverrideGradeChange.new(teacher, nil, nil, score)
  rec = Auditors::GradeChange::Record.new("id" => SecureRandom.uuid, "created_at" => Time.zone.now, "override_grade_change" => ov,
                                          "event_type" => "grade_change", "request_id" => SecureRandom.uuid)
  Auditors::GradeChange::Stream.insert(rec)
end
puts({ course: course.id, teacher_p: teacher_p.id, student_p: student_p.id }.to_json)
