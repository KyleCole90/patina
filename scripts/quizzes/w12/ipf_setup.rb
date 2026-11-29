# frozen_string_literal: true

# Twin quizzes with IP filters, for the take POST's request.remote_ip check.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 IP #{l}", account:, workflow_state: "available")
  s = User.create!(name: "IPS #{l}")
  sp = s.pseudonyms.create!(unique_id: "ips_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_student(s, enrollment_state: "active")
  qs = { "64.233.160.0" => "outside", "172.16.0.0/12" => "inside", "7.7.7.7/255.255.255.0" => "mask", "10.0.0.0/8,172.16.0.0/255.240.0.0" => "list" }.to_h do |f, k|
    q = c.quizzes.create!(title: "IP #{k} #{l}", ip_filter: f)
    q.quiz_questions.create!(question_data: { question_type: "essay_question", points_possible: 1, question_text: "x" })
    q.generate_quiz_data
    q.publish!
    [k, q.id]
  end
  { course: c.id, student: sp.id, quizzes: qs }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
