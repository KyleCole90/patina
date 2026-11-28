# frozen_string_literal: true
# Twin courses whose quizzes are module items with completion requirements.
account = Account.default
QD = [{ question_name: "MC", question_type: "multiple_choice_question", question_text: "<p>Pick</p>", points_possible: 2.0,
        answers: [{ id: 101, text: "A", weight: 100 }, { id: 102, text: "B", weight: 0 }] }].freeze
def twin(account, l)
  c = Course.create!(name: "W12 Module #{l}", account:, workflow_state: "available")
  s = User.create!(name: "MS #{l}")
  sp = s.pseudonyms.create!(unique_id: "ms_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_student(s, enrollment_state: "active")
  mk = lambda do |title|
    q = c.quizzes.create!(title:, quiz_type: "assignment")
    QD.each_with_index { |qd, i| q.quiz_questions.create!(position: i + 1, question_data: qd) }
    q.generate_quiz_data
    q.publish!
    q
  end
  view = mk.("View #{l}")
  score = mk.("Score #{l}")
  submit = mk.("Submit #{l}")
  m = c.context_modules.create!(name: "Mod #{l}")
  tv = m.add_item(id: view.id, type: "quiz")
  ts = m.add_item(id: score.id, type: "quiz")
  tsub = m.add_item(id: submit.id, type: "quiz")
  m.completion_requirements = { tv.id => { type: "must_view" }, ts.id => { type: "min_score", min_score: 1 }, tsub.id => { type: "must_submit" } }
  m.save!
  gated = mk.("Gated #{l}")
  m2 = c.context_modules.create!(name: "Mod2 #{l}")
  m2.add_item(id: gated.id, type: "quiz")
  m2.prerequisites = [{ id: m.id, type: "context_module", name: m.name }]
  m2.save!
  qids = ->(q) { q.quiz_questions.pluck(:id) }
  { course: c.id, student: sp.id, user: s.id, module: m.id, module2: m2.id, gated: gated.id, view: view.id, score: score.id, submit: submit.id,
    score_q: qids.(score), submit_q: qids.(submit) }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
