# frozen_string_literal: true

# Twin courses with quizzes_next and newquizzes_on_quiz_page for quizzes2 content exports.
account = Account.default
account.settings[:provision] = { "lti" => "lti url" }
account.save!
account.enable_feature!(:newquizzes_on_quiz_page)
def twin(account, l)
  c = Course.create!(name: "W12 Q2 #{l}", account:, workflow_state: "available")
  c.enable_feature!(:quizzes_next)
  t = User.create!(name: "Q2T #{l}")
  t.pseudonyms.create!(unique_id: "q2t_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  s = User.create!(name: "Q2S #{l}")
  c.enroll_student(s, enrollment_state: "active")
  q = Quizzes::Quiz.create!(title: "test quiz", description: "default quiz description", context: c)
  q2 = Quizzes::Quiz.create!(title: "survey", quiz_type: "survey", context: c, points_possible: 3)
  { course: c.id, teacher: t.pseudonyms.first.id, quiz: q.id, quiz2: q2.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
