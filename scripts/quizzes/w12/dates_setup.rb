# frozen_string_literal: true
# Twin quizzes for the date-only ("fancy midnight") quiz API update gate.
account = Account.default
def twin(account, l)
  c = Course.create!(name: "W12 Dates #{l}", account:, workflow_state: "available")
  t = User.create!(name: "DT #{l}")
  p = t.pseudonyms.create!(unique_id: "dt_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  s = User.create!(name: "DS #{l}")
  sp = s.pseudonyms.create!(unique_id: "ds_#{l}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s, enrollment_state: "active")
  qs = 4.times.map do |i|
    c.quizzes.create!(title: "D#{i} #{l}", quiz_type: "assignment", due_at: "Sun, 18 Mar 2018", lock_at: (i == 2 ? "Mon, 19 Mar 2018" : "Sun, 18 Mar 2018"), unlock_at: "Fri, 16 Mar 2018").id
  end
  { course: c.id, teacher: p.id, student: sp.id, quizzes: qs }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
