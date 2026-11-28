# frozen_string_literal: true
# Twin quizzes with fill-in-multiple-blanks and file upload answers for the results page gate.
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end
def twin(account, l)
  c = Course.create!(name: "W12 Results #{l}", account:, workflow_state: "available")
  t = mk(account, "RT #{l}")
  s = mk(account, "RS #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  g = mk(account, "RG #{l}")
  g.preferences[:enable_speedgrader_grade_by_question] = true
  g.save!
  c.enroll_teacher(g, enrollment_state: "active")
  c.enroll_student(s, enrollment_state: "active")
  q = c.quizzes.create!(title: "Results #{l}", quiz_type: "assignment", show_correct_answers: true)
  q.quiz_questions.create!(position: 1, question_data: {
    question_name: "FIMB", question_type: "fill_in_multiple_blanks_question", points_possible: 2.0,
    question_text: "<p>Roses are [color1], violets are [color2]</p>",
    answers: [{ id: 11, text: "red", weight: 100, blank_id: "color1", comments: "nice" }, { id: 12, text: "blue", weight: 100, blank_id: "color2" }]
  })
  q.quiz_questions.create!(position: 2, question_data: {
    question_name: "FU", question_type: "file_upload_question", points_possible: 3.0, question_text: "<p>Upload</p>", answers: []
  })
  q.quiz_questions.create!(position: 3, question_data: {
    question_name: "MC", question_type: "multiple_choice_question", points_possible: 1.0, question_text: "<p>Pick</p>",
    answers: [{ id: 21, text: "A", weight: 100 }, { id: 22, text: "B", weight: 0 }]
  })
  q.generate_quiz_data
  q.publish!
  qq = q.quiz_questions.order(:position).to_a
  qs = q.generate_submission(s)
  att = qs.attachments.create!(uploaded_data: StringIO.new("hello file"), filename: "answer.txt", display_name: "answer.txt", user: s)
  data = {
    "question_#{qq[0].id}_#{AssessmentQuestion.variable_id("color1")}" => "red",
    "question_#{qq[0].id}_#{AssessmentQuestion.variable_id("color2")}" => "green",
    "question_#{qq[1].id}" => [att.id.to_s],
    "question_#{qq[2].id}" => "21"
  }
  qs.submission_data = data
  qs.save!
  Quizzes::SubmissionGrader.new(qs).grade_submission
  { course: c.id, teacher: t.pseudonyms.first.id, gbq: g.pseudonyms.first.id, student: s.pseudonyms.first.id, user: s.id, quiz: q.id, qs: qs.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
