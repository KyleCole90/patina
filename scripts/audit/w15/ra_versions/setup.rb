# frozen_string_literal: true
# Twin courses, each an assignment with a grading rubric: assess, reassess,
# and resend the same assessment (simply_versioned on RubricAssessment).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "RA Teacher")
teacher.pseudonyms.create!(unique_id: "ra_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "RA Student")
student.pseudonyms.create!(unique_id: "ra_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "RA", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  asg = course.assignments.create!(title: "RA asg", points_possible: 5, submission_types: "online_text_entry")
  asg.submit_homework(student, body: "hi")
  rubric = course.rubrics.create!(title: "R", user: teacher, points_possible: 5,
                                  data: [{ id: "crit1", description: "C1", long_description: "", points: 5,
                                           ratings: [{ id: "r1", description: "Good", long_description: "", points: 5 },
                                                     { id: "r2", description: "Bad", long_description: "", points: 0 }] }])
  ra = rubric.associate_with(asg, course, purpose: "grading", use_for_grading: true)
  out[side] = { course: course.id, asg: asg.id, ra: ra.id, rubric: rubric.id, teacher: teacher.pseudonym.id,
                student: student.pseudonym.id, student_user: student.id, teacher_user: teacher.id,
                sub: asg.submissions.find_by(user: student).id }
end
puts "FIXTURES=" + JSON.generate(out)
