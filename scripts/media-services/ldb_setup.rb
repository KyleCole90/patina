# frozen_string_literal: true
# Fixture for the quiz submission endpoints on a quiz whose require_lockdown_browser
# column is set (w16 media-services). Twins: Rails acts on a, Rust on b.
require "json"
tag = SecureRandom.hex(4)
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "MS16 ldb #{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "MS16 ldb teacher #{k}")
  c.enroll_teacher(t, enrollment_state: "active")
  u = User.create!(name: "MS16 ldb student #{k}")
  u.pseudonyms.create!(unique_id: "ms16ldb#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(u, enrollment_state: "active")
  q = c.quizzes.create!(title: "LDB quiz", quiz_type: "assignment", require_lockdown_browser: true)
  qq = q.quiz_questions.create!(question_data: { question_name: "Q1", points_possible: 1, question_text: "pick",
                                                 question_type: "multiple_choice_question",
                                                 answers: [{ id: 1001, text: "yes", weight: 100 }, { id: 1002, text: "no", weight: 0 }] })
  q.generate_quiz_data
  q.workflow_state = "available"
  q.published_at = Time.now.utc
  q.save!
  out[k] = { course: c.id, quiz: q.id, question: qq.id, user: u.id, token: u.access_tokens.create!(purpose: "ms16").full_token }
end
puts out.to_json
