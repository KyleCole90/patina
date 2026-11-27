# frozen_string_literal: true
# Twin fixtures (rails/rust) for the web quiz submit parity gate.
account = Account.default

def mk_user(account, name)
  u = User.create!(name:, short_name: name, sortable_name: name)
  u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def mk_quiz(course, title, qtype, questions, opts = {})
  q = course.quizzes.create!({ title:, quiz_type: qtype, allowed_attempts: 2 }.merge(opts))
  questions.each_with_index { |qd, i| q.quiz_questions.create!(position: i + 1, question_data: qd) }
  q.generate_quiz_data
  q.publish!
  q
end

AUTO = [
  { question_name: "MC", question_type: "multiple_choice_question", question_text: "<p>Pick</p>", points_possible: 2.0,
    answers: [{ id: 101, text: "A", weight: 100 }, { id: 102, text: "B", weight: 0 }] },
  { question_name: "TF", question_type: "true_false_question", question_text: "<p>True?</p>", points_possible: 1.0,
    answers: [{ id: 201, text: "True", weight: 100 }, { id: 202, text: "False", weight: 0 }] },
  { question_name: "SA", question_type: "short_answer_question", question_text: "<p>Say</p>", points_possible: 1.5,
    answers: [{ id: 301, text: "hello", weight: 100 }] },
  { question_name: "MA", question_type: "multiple_answers_question", question_text: "<p>Many</p>", points_possible: 2.0,
    answers: [{ id: 401, text: "x", weight: 100 }, { id: 402, text: "y", weight: 100 }, { id: 403, text: "z", weight: 0 }] },
  { question_name: "NUM", question_type: "numerical_question", question_text: "<p>Pi</p>", points_possible: 1.0,
    answers: [{ id: 501, numerical_answer_type: "exact_answer", exact: 3.14, margin: 0.01, weight: 100 }] }
].freeze
ESSAY = [
  { question_name: "MC", question_type: "multiple_choice_question", question_text: "<p>Pick</p>", points_possible: 2.0,
    answers: [{ id: 101, text: "A", weight: 100 }, { id: 102, text: "B", weight: 0 }] },
  { question_name: "ES", question_type: "essay_question", question_text: "<p>Write</p>", points_possible: 5.0, answers: [] }
].freeze

def twin(account, label)
  c = Course.create!(name: "W12 Submit #{label}", account:, workflow_state: "available")
  t = mk_user(account, "Teach #{label}")
  s = mk_user(account, "Stud #{label}")
  o = mk_user(account, "Out #{label}")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s, enrollment_state: "active")
  graded = mk_quiz(c, "Graded #{label}", "assignment", AUTO, scoring_policy: "keep_highest")
  essay = mk_quiz(c, "Essay #{label}", "assignment", ESSAY)
  practice = mk_quiz(c, "Practice #{label}", "practice_quiz", AUTO)
  survey = mk_quiz(c, "Survey #{label}", "graded_survey", AUTO, points_possible: 7)
  badtok = mk_quiz(c, "BadTok #{label}", "assignment", AUTO)
  out = {}
  { graded:, essay:, practice:, survey:, badtok: }.each do |k, q|
    qs = q.generate_submission(s)
    qids = q.quiz_questions.order(:position).pluck(:id)
    out[k] = { quiz: q.id, qs: qs.id, token: qs.validation_token, attempt: qs.attempt, qids: }
  end
  { course: c.id, student: s.pseudonyms.first.id, student_user: s.id, teacher: t.pseudonyms.first.id, outsider: o.pseudonyms.first.id, quizzes: out }
end

puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
