# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Question types", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
questions = [
  { question_type: "fill_in_multiple_blanks_question", question_text: "<p>[first] plus [second] <input class='extra' title='x > y' name='question_other_blank'></p>",
    answers: [{ id: 11, text: "cat", blank_id: "first", weight: 100 }, { id: 12, text: "dog", blank_id: "second", weight: 100 }] },
  { question_type: "multiple_dropdowns_question", question_text: "<p>Pick [a] then [b]</p>",
    answers: [{ id: 21, text: "x<y", blank_id: "a", weight: 100 }, { id: 22, text: "z", blank_id: "a", weight: 0 },
              { id: 23, text: "B", blank_id: "b", weight: 100 }] },
  { question_type: "missing_word_question", question_text: "<p>Which</p>", text_after_answers: "<b>is correct?</b>",
    answers: [{ id: 31, text: "Red & blue", weight: 100 }, { id: 32, text: "Green", weight: 0 }] },
  { question_type: "file_upload_question", question_text: "<p>Upload here</p>", answers: [] }
]
quiz = course.quizzes.create!(title: "Mixed quiz", quiz_type: "practice_quiz")
ids = questions.map.with_index do |data, i|
  quiz.quiz_questions.create!(position: i + 1, saving_user: users[:t],
                              question_data: data.merge(question_name: "Item #{i + 1}", points_possible: 1)).id
end
quiz.generate_quiz_data
quiz.publish!
sub = quiz.generate_submission(users[:s])
sub.update_columns(submission_data: {
  "question_#{ids[0]}_#{AssessmentQuestion.variable_id('first')}" => 'cat<"&',
  "question_#{ids[1]}_#{AssessmentQuestion.variable_id('a')}" => "21",
  "question_#{ids[2]}" => "31"
})
out[:quiz] = quiz.id
out[:ids] = ids
quiz2 = course.quizzes.create!(title: "Preview", quiz_type: "practice_quiz")
quiz2.quiz_questions.create!(position: 1, saving_user: users[:t],
                             question_data: { question_name: "Short", question_type: "short_answer_question",
                                              question_text: "<p>Answer?</p>", points_possible: 1,
                                              answers: [{ id: 14, text: "yes", weight: 100 }] })
quiz2.generate_quiz_data
quiz2.publish!
out[:preview] = quiz2.id
quiz2.generate_submission(users[:s])
puts out.to_json
