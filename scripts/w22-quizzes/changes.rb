# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz updates", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
root.settings[:suppress_assignments] = true
root.save!
out[:section] = course.default_section.id
periods = course.grading_period_groups.create!(title: "Periods", weighted: false)
periods.grading_periods.create!(title: "First", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 3, 31))
periods.grading_periods.create!(title: "Second", start_date: Time.utc(2026, 4, 1), end_date: Time.utc(2026, 6, 30))
data = { question_name: "Short", question_type: "short_answer_question",
         question_text: "Capital of France?", points_possible: 1,
         answers: [{ id: 14, text: "Paris", weight: 100 }] }
bank = course.assessment_question_banks.create!(title: "Bank")
bank.assessment_questions.create!(question_data: data, saving_user: users[:t])
[1, 2].each do |picks|
  quiz = course.quizzes.create!(title: "Bank #{picks}", quiz_type: "practice_quiz")
  quiz.quiz_groups.create!(name: "Pick", assessment_question_bank: bank, pick_count: picks, question_points: 2)
  quiz.generate_quiz_data
  quiz.publish!
  out[:"bank#{picks}"] = quiz.id
end
out[:graded] = course.quizzes.create!(title: "Graded", quiz_type: "assignment",
                                       due_at: Time.utc(2026, 5, 15)).tap(&:publish!).id
quiz = course.quizzes.create!(title: "Retakes", quiz_type: "practice_quiz", time_limit: 10,
                               allowed_attempts: 3)
q = quiz.quiz_questions.create!(position: 1, saving_user: users[:t], question_data: data)
quiz.generate_quiz_data
quiz.publish!
out[:quiz] = quiz.id
out[:qid] = q.id
2.times do |index|
  sub = quiz.generate_submission(users[:s])
  sub.submission_data = [{ question_id: q.id, correct: false, points: 0, text: "no" }]
  sub.finished_at = Time.zone.now
  sub.workflow_state = "complete"
  sub.score = 0.0
  sub.save_with_versioning!
  out[:first] ||= sub.version_number
  out[:sub] = sub.id
end
quiz.quiz_questions.create!(position: 2, saving_user: users[:t], question_data: data.merge(question_name: "Extra"))
out[:started] = course.quizzes.create!(title: "Timing", quiz_type: "practice_quiz", time_limit: 10).tap do |timed|
  timed.publish!
  timed.generate_submission(users[:s])
end.id
puts out.to_json
