# frozen_string_literal: true
# Twin courses with a graded quiz; DELETE its assignment through the API
# (assignment.destroy -> Quizzes::Quiz#destroy).
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "DQ Teacher")
teacher.pseudonyms.create!(unique_id: "dq_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "DQ Student")
student.pseudonyms.create!(unique_id: "dq_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "DQ", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  quiz = course.quizzes.create!(title: "Test Quiz", quiz_type: "assignment", due_at: Time.utc(2031, 3, 4, 5, 6, 7))
  quiz.publish!
  quiz2 = course.quizzes.create!(title: "Moduled Quiz", quiz_type: "assignment")
  quiz2.publish!
  mod = course.context_modules.create!(name: "M")
  mod.add_item(id: quiz2.id, type: "quiz")
  out[side] = { course: course.id, asg: quiz.assignment.id, quiz: quiz.id, asg2: quiz2.assignment.id, quiz2: quiz2.id,
                teacher: teacher.pseudonym.id, student: student.pseudonym.id, group: quiz.assignment.assignment_group_id }
end
puts "FIXTURES=" + JSON.generate(out)
