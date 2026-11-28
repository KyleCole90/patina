# frozen_string_literal: true

# Twin courses with post_grades on, for the quiz edit page's "Sync to SIS" option.
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def twin(account, l)
  sub = account.sub_accounts.create!(name: "W12 SIS #{l}")
  sub.settings[:sis_default_grade_export] = { value: true }
  sub.save!
  c = Course.create!(name: "W12 SIS #{l}", account: sub, workflow_state: "available")
  c.enable_feature!(:post_grades)
  t = mk(account, "SIST #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  graded = c.quizzes.create!(title: "Graded #{l}", quiz_type: "assignment")
  graded.publish!
  graded.assignment.update!(post_to_sis: true)
  unsynced = c.quizzes.create!(title: "Unsynced #{l}", quiz_type: "assignment")
  unsynced.publish!
  practice = c.quizzes.create!(title: "Practice #{l}", quiz_type: "practice_quiz")
  plain = Course.create!(name: "W12 noSIS #{l}", account:, workflow_state: "available")
  plain.enroll_teacher(t, enrollment_state: "active")
  pq = plain.quizzes.create!(title: "Plain #{l}", quiz_type: "assignment")
  { course: c.id, plain: plain.id, teacher: t.pseudonyms.first.id, quizzes: [graded.id, unsynced.id, practice.id], plain_quiz: pq.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
