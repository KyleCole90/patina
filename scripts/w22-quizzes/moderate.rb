# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz moderation", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
%i[t s o].each do |role|
  user = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
quiz = course.quizzes.create!(title: "Moderate")
quiz.publish!
out[:quiz] = quiz.id
51.times do |i|
  user = User.create!(name: "Learner %03d" % i, workflow_state: "registered")
  course.enroll_student(user, enrollment_state: "active")
end
puts out.to_json
