# frozen_string_literal: true

# Gate 1 seed for w20-quizzes: a course with a teacher, a student, an
# outsider and an account admin; quizzes with file links, IP filters, the
# lockdown columns and an overdue untaken submission; question banks.
require "json"
root = Account.default
mk = lambda do |n|
  u = User.create!(name: "w20q #{n}", short_name: "w20q #{n}", sortable_name: "#{n}, w20q", workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: "w20q#{n}#{SecureRandom.hex(3)}@example.com", account: root)
  [u, p]
end
t, tp = mk.("teacher")
s, sp = mk.("student")
o, op = mk.("outsider")
a, ap = mk.("admin")
root.account_users.create!(user: a)
c = Course.create!(name: "w20q course", account: root, workflow_state: "available")
c.enroll_teacher(t, enrollment_state: "active")
c.enroll_student(s, enrollment_state: "active")
f = c.attachments.create!(uploaded_data: StringIO.new("hello"), filename: "hello.txt", display_name: "hello.txt")
link = %(<p>see <a href="/courses/#{c.id}/files/#{f.id}/download">file</a> <img src="/courses/#{c.id}/files/#{f.id}/preview"></p>)
# only the links quiz links the file: a link sends most quiz pages to Rails
mc = lambda do |text, html|
  { question_name: "MC", question_type: "multiple_choice_question", question_text: text, points_possible: 2.0,
    answers: [{ id: 101, text: "A", html:, weight: 100 }, { id: 102, text: "B", weight: 0 }] }
end
mkq = lambda do |title, opts = {}, text = "<p>Pick</p>", html = "<p>A</p>"|
  q = c.quizzes.create!({ title:, quiz_type: "assignment" }.merge(opts))
  q.quiz_questions.create!(position: 1, question_data: mc.(text, html), saving_user: t)
  q.generate_quiz_data
  q.publish!
  q
end
sub = ->(q) { q.generate_submission(s) }
linkq = mkq.("links", {}, link, link)
lq = sub.(linkq)
ipq = mkq.("ip denied", ip_filter: "10.255.0.0/16")
iq = sub.(ipq)
ipq2 = mkq.("ip denied new", ip_filter: "10.255.0.0/16")
ipok = mkq.("ip ok", ip_filter: "0.0.0.0/0")
okq = sub.(ipok)
ldb = mkq.("lockdown")
ldb.update_columns(require_lockdown_browser: true, require_lockdown_browser_for_results: true, require_lockdown_browser_monitor: true)
ldq = sub.(ldb)
Quizzes::SubmissionGrader.new(ldq).grade_submission
hist = mkq.("overdue", time_limit: 30)
hq = sub.(hist)
hq.update_columns(started_at: Time.utc(2026, 5, 4, 10), end_at: Time.utc(2026, 5, 4, 11))
s2, = mk.("student2")
c.enroll_student(s2, enrollment_state: "active")
hq2 = hist.generate_submission(s2)
hq2.update_columns(started_at: Time.utc(2026, 5, 4, 9), end_at: Time.utc(2026, 5, 4, 10))
cb = c.assessment_question_banks.create!(title: "w20q course bank")
qd = ->(name, text, pos) { { question_name: name, question_type: "multiple_choice_question", question_text: text, points_possible: 1.0, position: pos, answers: [{ id: 7, text: "x", weight: 100 }] } }
aqs = [["b", "<p>plain</p>", 2], ["a", link, 1], ["a", "<p>tie</p>", 1], ["c", "<p>third</p>", nil]].map do |n, tx, pos|
  aq = cb.assessment_questions.create!(question_data: qd.(n, tx, pos), saving_user: t)
  aq.update_columns(name: n, position: pos)
  aq
end
gone = cb.assessment_questions.create!(question_data: qd.("gone", "<p>gone</p>", 3), saving_user: t)
gone.destroy
ab = root.assessment_question_banks.create!(title: "w20q account bank")
ab.assessment_questions.create!(question_data: qd.("acct", "<p>acct</p>", 1), saving_user: t)
db = c.assessment_question_banks.create!(title: "w20q deleted bank")
db.destroy
AssessmentQuestionBankUser.create!(assessment_question_bank: cb, user: o)
puts({ root: root.id, c: c.id, f: f.id, t_p: tp.id, s_p: sp.id, o_p: op.id, a_p: ap.id,
       linkq: linkq.id, lq: lq.id, lq_tok: lq.validation_token, lq_qid: linkq.quiz_questions.first.id,
       ipq: ipq.id, iq: iq.id, iq_tok: iq.validation_token, iq_qid: ipq.quiz_questions.first.id, ipq2: ipq2.id,
       ipok: ipok.id, okq: okq.id, okq_tok: okq.validation_token,
       ldb: ldb.id, ldq: ldq.id, hist: hist.id, hq: hq.id, hq2: hq2.id,
       cb: cb.id, ab: ab.id, db: db.id, aq: aqs.first.id }.to_json)
