# frozen_string_literal: true

# Gate 1 seed for w22-quizzes: an AMS course, an enhanced-rubrics course,
# quizzes to destroy (module items, conditional release, graded
# submissions) and submissions whose data is already graded.
require "json"
root = Account.default
mk = lambda do |n|
  u = User.create!(name: "w22q #{n}", short_name: "w22q #{n}", sortable_name: "#{n}, w22q", workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: "w22q#{n}#{SecureRandom.hex(3)}@example.com", account: root)
  [u, p]
end
t, tp = mk.("teacher")
s, sp = mk.("student")
o, op = mk.("outsider")
mkc = lambda do |name|
  c = Course.create!(name:, account: root, workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s, enrollment_state: "active")
  c
end
mc = { question_name: "MC", question_type: "multiple_choice_question", question_text: "<p>Pick</p>", points_possible: 2.0,
       answers: [{ id: 101, text: "A", weight: 100 }, { id: 102, text: "B", weight: 0 }] }
mkq = lambda do |c, title, opts = {}|
  q = c.quizzes.create!({ title:, quiz_type: "assignment" }.merge(opts))
  q.quiz_questions.create!(position: 1, question_data: mc, saving_user: t)
  q.generate_quiz_data
  q.publish!
  q
end

# AMS
ams = mkc.("w22q ams")
root.enable_feature!(:ams_root_account_integration)
ams.enable_feature!(:ams_course_integration)
amsq = mkq.(ams, "ams quiz")

# enhanced rubrics
Account.site_admin.enable_feature!(:enhanced_rubrics_assignments)
er = mkc.("w22q rubrics")
er.enable_feature!(:enhanced_rubrics)
erq = mkq.(er, "rubric quiz")
rubric = er.rubrics.create!(title: "w22q rubric", user: t, data: [{ points: 5, description: "Crit", id: "c1", ratings: [{ points: 5, description: "Full", id: "r1" }, { points: 0, description: "None", id: "r2" }] }])
rubric.associate_with(erq.assignment, er, purpose: "grading", use_for_grading: true)
erq2 = mkq.(er, "no rubric quiz")
erp = mkq.(er, "practice", quiz_type: "practice_quiz")

# destroy
d = mkc.("w22q destroy")
mod = d.context_modules.create!(name: "w22q module")
dprac = mkq.(d, "practice in module", quiz_type: "practice_quiz")
dprac_tag = mod.add_item(type: "quiz", id: dprac.id)
mod.completion_requirements = [{ id: dprac_tag.id, type: "must_submit" }]
mod.save!
dgr = mkq.(d, "graded in module")
mod.add_item(type: "quiz", id: dgr.id)
dsub = mkq.(d, "graded with submissions")
qs = dsub.generate_submission(s)
Quizzes::SubmissionGrader.new(qs).grade_submission
dcr = mkq.(d, "conditional release trigger")
other = d.assignments.create!(title: "w22q released", points_possible: 10)
rule = ConditionalRelease::Rule.create!(course: d, trigger_assignment: dcr.assignment)
range = rule.scoring_ranges.create!(lower_bound: 0.0, upper_bound: 1.0)
set = range.assignment_sets.create!
set.assignment_set_associations.create!(assignment: other)
dlti = mkq.(d, "deleted tag")
tag2 = mod.add_item(type: "quiz", id: dlti.id)
tag2.destroy

# already graded
g = mkc.("w22q graded")
gq = mkq.(g, "graded data", time_limit: 10)
gs = gq.generate_submission(s)
gs.update_columns(submission_data: [{ "question_id" => 1, "correct" => true, "points" => 2.0 }],
                  started_at: Time.utc(2026, 5, 4, 10), end_at: Time.utc(2026, 5, 4, 10, 10))
PluginSetting.where(name: "respondus_soap_endpoint").delete_all

# question types the take decorates (no shuffling, one calculated answer)
tk = mkc.("w22q take")
tq = tk.quizzes.create!(title: "decorate", quiz_type: "assignment", shuffle_answers: false)
tq.quiz_questions.create!(position: 1, saving_user: t, question_data: {
  question_name: "FIMB", question_type: "fill_in_multiple_blanks_question", points_possible: 2.0,
  question_text: "<p>Roses are [color1] and [color2] \\1 & more [color1]</p>",
  answers: [{ id: 201, text: "red", weight: 100, blank_id: "color1" }, { id: 202, text: "blue", weight: 100, blank_id: "color2" }] })
tq.quiz_questions.create!(position: 2, saving_user: t, question_data: {
  question_name: "DD", question_type: "multiple_dropdowns_question", points_possible: 2.0,
  question_text: "<p>Pick [a] then [b]</p>",
  answers: [{ id: 301, text: "x<y \"q\"", weight: 100, blank_id: "a" }, { id: 302, text: "z", weight: 0, blank_id: "a" },
            { id: 303, text: "w's", weight: 100, blank_id: "b" }] })
tq.quiz_questions.create!(position: 3, saving_user: t, question_data: {
  question_name: "Calc", question_type: "calculated_question", points_possible: 1.0,
  question_text: "<p>What is [x] + [y] with [big]?</p>",
  variables: [{ name: "x", min: 1, max: 9, scale: 0 }, { name: "y", min: 1, max: 9, scale: 2 }, { name: "big", min: 1, max: 9, scale: 0 }],
  formulas: [{ formula: "x+y" }],
  answers: [{ id: 401, weight: 100, answer: 5.25, variables: [{ name: "x", value: 3.0 }, { name: "y", value: 2.25 }, { name: "big", value: 1234567.0 }] }] })
tq.quiz_questions.create!(position: 4, saving_user: t, question_data: {
  question_name: "Text", question_type: "text_only_question", question_text: "<p>Note</p>" })
tq.quiz_questions.create!(position: 5, saving_user: t, question_data: mc)
tq.generate_quiz_data
tq.publish!
wide = mkq.(tk, "Wide deadline", quiz_type: "practice_quiz")
wide.update_column(:lock_at, Time.utc(294275, 12, 31, 23, 59, 59, 123456))

# polls and AI experiences ids
poll = Polling::Poll.create!(user: t, question: "w22q?")
poll.poll_choices.create!(text: "yes", is_correct: true, position: 1)
ai = mkc.("w22q ai")
ai.update!(sis_source_id: "w22qai#{SecureRandom.hex(2)}")
ai.enable_feature!(:ai_experiences)
puts({ root: root.id, t_p: tp.id, s_p: sp.id, o_p: op.id,
       ams: ams.id, amsq: amsq.id,
       er: er.id, erq: erq.id, erq2: erq2.id, erp: erp.id,
       d: d.id, dprac: dprac.id, dgr: dgr.id, dsub: dsub.id, dcr: dcr.id, dlti: dlti.id,
       poll: poll.id, ai: ai.id, ai_sis: ai.sis_source_id, g: g.id, gq: gq.id, gs: gs.id, gs_tok: gs.validation_token, gs_att: gs.attempt, tk: tk.id, tq: tq.id, wide: wide.id }.to_json)
