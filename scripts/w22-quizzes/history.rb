# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz history", account: root, workflow_state: "available", is_public: true)
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
end
course.enroll_teacher(users[:t], enrollment_state: "active")
course.enroll_student(users[:s], enrollment_state: "active")
questions = [
  { question_type: "fill_in_multiple_blanks_question", question_text: "<p>[first] plus [second]</p>",
    answers: [{ id: 11, text: "cat", blank_id: "first", weight: 100 }, { id: 12, text: "dog", blank_id: "second", weight: 100 }] },
  { question_type: "multiple_dropdowns_question", question_text: "<p>Pick [a] then [b]</p>",
    answers: [{ id: 21, text: "x<y", blank_id: "a", weight: 100 }, { id: 22, text: "z", blank_id: "a", weight: 0 },
              { id: 23, text: "B", blank_id: "b", weight: 100 }] },
  { question_type: "missing_word_question", question_text: "<p>Which</p>",
    answers: [{ id: 31, text: "Red & blue", weight: 100 }, { id: 32, text: "Green", weight: 0 }] },
  { question_type: "matching_question", question_text: "<p>Match</p>",
    answers: [{ id: 41, left: "A", right: "One", match_id: 61 }, { id: 42, left: "B", right: "Two", match_id: 62 }],
    matches: [{ match_id: 61, text: "One" }, { match_id: 62, text: "Two" }, { match_id: 63, text: "Three" }] }
]
quiz = course.quizzes.create!(title: "History", quiz_type: "practice_quiz", allowed_attempts: -1)
ids = questions.map.with_index do |data, i|
  quiz.quiz_questions.create!(position: i + 1, saving_user: users[:t],
                              question_data: data.merge(question_name: "Item #{i + 1}", points_possible: 1)).id
end
quiz.generate_quiz_data
quiz.publish!
out[:quiz] = quiz.id
{ anonymous: SecureRandom.hex(10), student: users[:s] }.each do |role, user|
  sub = quiz.generate_submission(user)
  sub.submission_data = [
    { question_id: ids[0], correct: true, points: 1, answer_for_first: "cat", answer_for_second: "dog" },
    { question_id: ids[1], correct: false, points: 0, answer_id_for_a: 22 },
    { question_id: ids[2], correct: true, points: 1, answer_id: 31 },
    { question_id: ids[3], correct: false, points: 0, answer_41: "61", answer_42: "63" }
  ]
  sub.finished_at = Time.zone.now
  sub.workflow_state = role == :anonymous ? "complete" : "pending_review"
  sub.score = 2.0
  sub.save_with_versioning!
  out[role] = sub.id
end
quiz.with_versioning { quiz.update!(points_possible: 5) }
puts out.to_json
