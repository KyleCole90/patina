# frozen_string_literal: true

# Twin quizzes with a group pulling from a question bank, for quizzes#edit.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 BankGroup #{l}", account:, workflow_state: "available")
  t = User.create!(name: "BGT #{l}")
  p = t.pseudonyms.create!(unique_id: "bgt_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  bank = c.assessment_question_banks.create!(title: "Bank <#{l}>")
  3.times do |i|
    bank.assessment_questions.create!(question_data: { question_name: "B#{i}", question_type: "multiple_choice_question", points_possible: 1,
                                                       question_text: "<p>Q#{i}</p>", answers: [{ id: 1, text: "A", weight: 100 }] })
  end
  q = c.quizzes.create!(title: "BankGroup #{l}", quiz_type: "assignment")
  q.quiz_groups.create!(name: "From bank", pick_count: 2, question_points: 1, assessment_question_bank: bank, position: 1)
  q.quiz_questions.create!(position: 2, question_data: { question_name: "Own", question_type: "true_false_question", points_possible: 1,
                                                         question_text: "<p>T?</p>", answers: [{ id: 3, text: "True", weight: 100 }, { id: 4, text: "False", weight: 0 }] })
  { course: c.id, quiz: q.id, teacher: p.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
