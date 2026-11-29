# frozen_string_literal: true

# Twin courses for quizzes#managed_quiz_data (the message-students data).
account = Account.default
def mk(account, n, sortable = nil)
  u = User.create!(name: n, sortable_name: sortable)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def mkquiz(c, title, type, anon: false)
  q = c.quizzes.create!(title:, quiz_type: type, anonymous_submissions: anon)
  q.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 1, question_text: "x" })
  q.generate_quiz_data
  q.publish!
  q
end

def twin(account, l)
  c = Course.create!(name: "W12 MQ #{l}", account:, workflow_state: "available")
  t = mk(account, "MT #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  studs = [mk(account, "Zed Student #{l}", "Student, Zed"), mk(account, "Amy Student #{l}", "Student, Amy"), mk(account, "Bo Student #{l}", "Student, Bo")]
  studs.each { |s| c.enroll_student(s, enrollment_state: "active") }
  c.enrollments.where(user: studs[2]).first.deactivate
  graded = mkquiz(c, "MQ graded #{l}", "assignment")
  survey = mkquiz(c, "MQ survey #{l}", "survey", anon: true)
  empty = mkquiz(c, "MQ empty #{l}", "practice_quiz")
  [graded, survey].each do |q|
    s1 = q.generate_submission(studs[0])
    s1.submission_data = {}
    s1.save!
    Quizzes::SubmissionGrader.new(s1).grade_submission
    q.generate_submission(studs[2]) # untaken
  end
  # a logged-out taker's submission
  graded.quiz_submissions.create!(temporary_user_code: "tmp_#{SecureRandom.hex(8)}", workflow_state: "complete", attempt: 1, quiz_version: 1, was_preview: false)
  { course: c.id, teacher: t.pseudonyms.first.id, quizzes: { graded: graded.id, survey: survey.id, empty: empty.id } }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
