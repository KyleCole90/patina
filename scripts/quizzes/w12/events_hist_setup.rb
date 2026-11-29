# frozen_string_literal: true

# Twin quizzes whose first attempt (now a version) logged events, for
# quiz_submission_events#index?attempt=1.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 EH #{l}", account:, workflow_state: "available")
  c.enable_feature!(:quiz_log_auditing)
  t = User.create!(name: "EHT #{l}")
  tp = t.pseudonyms.create!(unique_id: "eht_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  s = User.create!(name: "EHS #{l}")
  s.pseudonyms.create!(unique_id: "ehs_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s, enrollment_state: "active")
  q = c.quizzes.create!(title: "EH #{l}", quiz_type: "assignment", allowed_attempts: 2)
  q.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 1, question_text: "x" })
  q.generate_quiz_data
  q.publish!
  qs = q.generate_submission(s)
  started = qs.started_at
  [1, 2, 3].each do |i|
    Quizzes::QuizSubmissionEvent.create!(quiz_submission: qs, attempt: 1, event_type: "page_focused", event_data: { n: i },
                                         created_at: started + i.seconds, root_account_id: account.id)
  end
  # one from before the attempt started (excluded) and one from attempt 2
  Quizzes::QuizSubmissionEvent.create!(quiz_submission: qs, attempt: 1, event_type: "page_blurred", event_data: {},
                                       created_at: started - 5.seconds, root_account_id: account.id)
  qs.submission_data = {}
  qs.save!
  Quizzes::SubmissionGrader.new(qs).grade_submission
  qs = q.generate_submission(s)
  Quizzes::QuizSubmissionEvent.create!(quiz_submission: qs, attempt: 2, event_type: "page_focused", event_data: { n: 9 },
                                       created_at: qs.started_at + 1.second, root_account_id: account.id)
  { course: c.id, quiz: q.id, qs: qs.id, teacher: tp.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
