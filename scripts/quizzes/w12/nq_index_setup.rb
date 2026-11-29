# frozen_string_literal: true

# Twin courses with classic quizzes and New Quizzes for the quizzes#index gate.
# NQ_PAGE=off turns newquizzes_on_quiz_page off.
if ENV["NQ_PAGE"] == "off"
  Account.site_admin.disable_feature! :newquizzes_on_quiz_page
else
  Account.site_admin.enable_feature! :newquizzes_on_quiz_page
end
account = Account.default
account.settings[:provision] = { "lti" => "lti url" }
account.save!
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def twin(account, l)
  c = Course.create!(name: "W12 NQ #{l}", account:, workflow_state: "available")
  t = mk(account, "NT #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  s = mk(account, "NS #{l}")
  c.enroll_student(s, enrollment_state: "active")
  c.enable_feature! :quizzes_next
  c.context_external_tools.create!(name: "Quizzes.Next", consumer_key: "k", shared_secret: "s", tool_id: "Quizzes 2", url: "http://example.com/launch")
  q1 = c.quizzes.create!(title: "Classic graded #{l}", quiz_type: "assignment", due_at: 3.days.from_now.change(usec: 0))
  q1.publish!
  c.quizzes.create!(title: "Classic survey #{l}", quiz_type: "survey").publish!
  c.quizzes.create!(title: "Classic practice #{l}", quiz_type: "practice_quiz").publish!
  n1 = c.assignments.new(title: "NQ graded #{l}", due_at: 2.days.from_now.change(usec: 0), points_possible: 5)
  n1.quiz_lti!
  n1.save!
  n2 = c.assignments.new(title: "NQ survey #{l}")
  n2.quiz_lti!
  n2.settings = { "new_quizzes" => { "type" => "graded_survey" } }
  n2.save!
  n3 = c.assignments.new(title: "NQ draft #{l}", workflow_state: "unpublished")
  n3.quiz_lti!
  n3.save!
  { course: c.id, teacher: t.pseudonyms.first.id, student: s.pseudonyms.first.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
