# frozen_string_literal: true

# Twin graded quizzes with complete, in-progress and pending-review attempts, for
# the quiz submissions API's include[]=submission (submission_status).
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def twin(account, l)
  c = Course.create!(name: "W12 SS #{l}", account:, workflow_state: "available")
  t = mk(account, "SST #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  studs = (0..2).map { |i| mk(account, "SSS#{i} #{l}").tap { |u| c.enroll_student(u, enrollment_state: "active") } }
  q = c.quizzes.create!(title: "SS #{l}", quiz_type: "assignment")
  q.quiz_questions.create!(question_data: { question_type: "multiple_choice_question", points_possible: 1, question_text: "x",
                                            answers: [{ id: 1, text: "A", weight: 100 }, { id: 2, text: "B", weight: 0 }] })
  q.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 1, question_text: "y" }) if l
  q.generate_quiz_data
  q.publish!
  done = q.generate_submission(studs[0])
  done.submission_data = { "question_#{q.quiz_questions.first.id}" => "1" }
  done.save!
  Quizzes::SubmissionGrader.new(done).grade_submission
  q.generate_submission(studs[1]) # untaken
  { course: c.id, teacher: t.pseudonyms.first.id, quiz: q.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
