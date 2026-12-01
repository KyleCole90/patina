# frozen_string_literal: true
# Twin courses for the pages whose asset-access log (and modules'
# progression evaluation) now runs only after the page renders, plus
# quizzes#index, which Rust never logged.
require "json"
tag = "#{Process.pid}_#{rand(100_000)}"
teacher = User.create!(name: "AL16 Teacher")
teacher.pseudonyms.create!(unique_id: "al16_t_#{tag}@example.com", account: Account.default)
student = User.create!(name: "AL16 Student")
student.pseudonyms.create!(unique_id: "al16_s_#{tag}@example.com", account: Account.default)
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "AL16", workflow_state: "available")
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  quiz = course.quizzes.create!(title: "Q")
  quiz.publish!
  topic = course.discussion_topics.create!(title: "T", message: "m")
  mod = course.context_modules.create!(name: "M")
  mod.add_item(type: "discussion_topic", id: topic.id)
  out[side] = { course: course.id, quiz: quiz.id, qasg: quiz.assignment_id, ag: quiz.assignment.assignment_group_id, sec0: course.default_section.id, topic: topic.id, mod: mod.id,
                teacher: teacher.pseudonym.id, student: student.pseudonym.id, teacher_user: teacher.id,
                token: teacher.access_tokens.create!(purpose: "al16").full_token }
end
puts "FIXTURES=" + JSON.generate(out)
