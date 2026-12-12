# frozen_string_literal: true

# PublicAccessSpec plus the boundaries of QuizzesController#show.
root = Account.default
out = { root: root.id }
public_course = Course.create!(name: "Public quizzes", account: root, workflow_state: "available",
                               is_public: true, is_public_to_auth_users: true)
private_course = Course.create!(name: "Private quizzes", account: root, workflow_state: "available")
out[:public] = public_course.id
out[:private] = private_course.id
%i[t s o].each do |role|
  user = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  public_course.enroll_teacher(user, enrollment_state: "active") if role == :t
  out[:student] = user.id if role == :s
  public_course.enroll_student(user, enrollment_state: "active") if role == :s
end
out[:default] = public_course.quizzes.create!.tap(&:publish!).id
%w[assignment practice_quiz survey graded_survey].each do |kind|
  quiz = public_course.quizzes.create!(title: kind, description: "<p>Instructions</p>", quiz_type: kind)
  quiz.publish!
  out[kind] = quiz.id
end
out[:draft] = public_course.quizzes.create!(title: "Unpublished").id
out[:deleted] = public_course.quizzes.create!(title: "Deleted").tap(&:destroy).id
out[:restricted] = public_course.quizzes.create!(title: "Restricted", only_visible_to_overrides: true).tap(&:publish!).id
out[:locked] = public_course.quizzes.create!(title: "Locked", unlock_at: 2.years.from_now, quiz_type: "practice_quiz").tap(&:publish!).id
out[:sequential] = public_course.quizzes.create!(title: "Sequential", quiz_type: "practice_quiz",
                                                one_question_at_a_time: true, cant_go_back: true).tap(&:publish!).id
out[:private_quiz] = private_course.quizzes.create!(title: "Private").tap(&:publish!).id
out[:settings_token] = Quizzes::QuizSubmission.create!(quiz_id: out["survey"], user_id: out[:student],
                                                        workflow_state: "settings_only").validation_token
puts out.to_json
