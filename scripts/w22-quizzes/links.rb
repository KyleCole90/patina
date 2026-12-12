# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz resources", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
Tempfile.create(["linked", ".txt"]) do |file|
  file.write("linked")
  file.flush
  out[:file] = Attachment.create!(context: course, folder: Folder.root_folders(course).first,
                                  filename: "linked.txt", display_name: "linked.txt", content_type: "text/plain",
                                  uploaded_data: Rack::Test::UploadedFile.new(file.path, "text/plain")).id
end
data = { question_type: "essay_question", question_name: "Article", question_text: "Why?", points_possible: 1, answers: [] }
bank = course.assessment_question_banks.create!(title: "Resources")
out[:bank] = bank.id
out[:aq] = bank.assessment_questions.create!(question_data: data, updating_user: users[:t]).id
quiz = course.quizzes.create!(title: "Essay", quiz_type: "practice_quiz")
out[:question] = quiz.quiz_questions.create!(position: 1, saving_user: users[:t], question_data: data).id
quiz.generate_quiz_data
quiz.publish!
out[:quiz] = quiz.id
out[:token] = quiz.generate_submission(users[:s]).validation_token
outcome = root.created_learning_outcomes.create!(title: "Competency", short_description: "Competency")
root.root_outcome_group.add_outcome(outcome)
outcome.align(bank, root, mastery_score: 0.75)
puts out.to_json
