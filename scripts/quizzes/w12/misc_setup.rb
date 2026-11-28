# frozen_string_literal: true
# Twin courses for small quiz targets: jsonapi index/create, not-visible show/history.
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end
def twin(account, l)
  c = Course.create!(name: "W12 Misc #{l}", account:, workflow_state: "available")
  t = mk(account, "MT #{l}")
  s1 = mk(account, "MS1 #{l}")
  s2 = mk(account, "MS2 #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s1, enrollment_state: "active")
  c.enroll_student(s2, enrollment_state: "active")
  3.times { |i| c.quizzes.create!(title: "Q#{i} #{l}", quiz_type: "assignment").publish! }
  hidden = c.quizzes.create!(title: "Hidden #{l}", quiz_type: "assignment", only_visible_to_overrides: true)
  hidden.quiz_questions.create!(position: 1, question_data: { question_name: "MC", question_type: "multiple_choice_question", question_text: "<p>x</p>", points_possible: 1.0, answers: [{ id: 1, text: "A", weight: 100 }] })
  hidden.generate_quiz_data
  hidden.publish!
  # s2 took it before the override was removed
  qs = hidden.generate_submission(s2)
  qs.complete!({})
  sub = qs.reload.submission
  ContentParticipation.where(content: sub, user: s2).update_all(workflow_state: "read") if sub
  draft = c.quizzes.create!(title: "Q9 #{l}", quiz_type: "assignment")
  { draft: draft.id, course: c.id, teacher: t.pseudonyms.first.id, s1: s1.pseudonyms.first.id, s2: s2.pseudonyms.first.id, s2_user: s2.id, hidden: hidden.id, qs: qs.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
