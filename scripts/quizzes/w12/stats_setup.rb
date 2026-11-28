# frozen_string_literal: true

# Twin quizzes with every analyzable question type for the quiz statistics gate.
account = Account.default
def mk(account, n)
  u = User.create!(name: n)
  u.pseudonyms.create!(unique_id: "#{n.downcase.tr(" ", "_")}_#{SecureRandom.hex(4)}@example.com", account:, password: "asdfasdf1234", password_confirmation: "asdfasdf1234")
  u
end

def answer(qs, data)
  qs.submission_data = data
  qs.save!
  Quizzes::SubmissionGrader.new(qs).grade_submission
  qs.reload
end

def twin(account, l)
  c = Course.create!(name: "W12 Stats #{l}", account:, workflow_state: "available")
  sec2 = c.course_sections.create!(name: "Second #{l}")
  t = mk(account, "ST #{l}")
  c.enroll_teacher(t, enrollment_state: "active")
  studs = (1..4).map do |i|
    s = mk(account, "S#{i} #{l}")
    c.enroll_student(s, enrollment_state: "active", section: (i == 3) ? sec2 : c.default_section)
    s
  end
  q = c.quizzes.create!(title: "Stats #{l}", quiz_type: "assignment", allowed_attempts: 2)
  qd = [
    { question_name: "MC", question_type: "multiple_choice_question", points_possible: 1, question_text: "<p>Pick</p>",
      answers: [{ id: 21, text: "A", weight: 100 }, { id: 22, text: "", html: "<b>B</b>", weight: 0 }, { id: 23, text: "C", weight: 0 }] },
    { question_name: "TF", question_type: "true_false_question", points_possible: 1, question_text: "<p>True?</p>",
      answers: [{ id: 31, text: "True", weight: 100 }, { id: 32, text: "False", weight: 0 }] },
    { question_name: "SA", question_type: "short_answer_question", points_possible: 1, question_text: "<p>Color?</p>",
      answers: [{ id: 41, text: "red", weight: 100 }, { id: 42, text: "crimson", weight: 100 }] },
    { question_name: "FIMB", question_type: "fill_in_multiple_blanks_question", points_possible: 2, question_text: "<p>[a] and [b]</p>",
      answers: [{ id: 51, text: "x", weight: 100, blank_id: "a" }, { id: 52, text: "y", weight: 100, blank_id: "b" }] },
    { question_name: "MD", question_type: "multiple_dropdowns_question", points_possible: 2, question_text: "<p>[c] [d]</p>",
      answers: [{ id: 61, text: "c1", weight: 100, blank_id: "c" }, { id: 62, text: "c2", weight: 0, blank_id: "c" },
                { id: 63, text: "d1", weight: 100, blank_id: "d" }, { id: 64, text: "d2", weight: 0, blank_id: "d" }] },
    { question_name: "MA", question_type: "multiple_answers_question", points_possible: 2, question_text: "<p>Which?</p>",
      answers: [{ id: 71, text: "m1", weight: 100 }, { id: 72, text: "m2", weight: 100 }, { id: 73, text: "m3", weight: 0 }] },
    { question_name: "MT", question_type: "matching_question", points_possible: 2, question_text: "<p>Match</p>",
      answers: [{ id: 81, left: "L1", right: "R1", text: "L1", match_id: 801, weight: 100 }, { id: 82, left: "L2", right: "R2", text: "L2", match_id: 802, weight: 100 }],
      matches: [{ match_id: 801, text: "R1" }, { match_id: 802, text: "R2" }, { match_id: 803, text: "R3" }] },
    { question_name: "NUM", question_type: "numerical_question", points_possible: 1, question_text: "<p>Number</p>",
      answers: [{ id: 91, numerical_answer_type: "exact_answer", exact: 5, margin: 0.5, weight: 100 },
                { id: 92, numerical_answer_type: "range_answer", start: 10, end: 12, weight: 100 },
                { id: 93, numerical_answer_type: "precision_answer", approximate: 3.14, precision: 2, weight: 100 }] },
    { question_name: "ESS", question_type: "essay_question", points_possible: 4, question_text: "<p>Write</p>", answers: [] },
    { question_name: "FU", question_type: "file_upload_question", points_possible: 1, question_text: "<p>Upload</p>", answers: [] },
    { question_name: "TXT", question_type: "text_only_question", points_possible: 0, question_text: "<p>Read me</p>", answers: [] },
  ]
  qd.each_with_index { |d, i| q.quiz_questions.create!(position: i + 1, question_data: d) }
  q.generate_quiz_data
  q.publish!
  qq = q.quiz_questions.order(:position).to_a
  vid = ->(b) { AssessmentQuestion.variable_id(b) }
  key = ->(i) { "question_#{qq[i].id}" }
  right = {
    key[0] => "21", key[1] => "31", key[2] => "red",
    "#{key[3]}_#{vid["a"]}" => "x", "#{key[3]}_#{vid["b"]}" => "y",
    "#{key[4]}_#{vid["c"]}" => "61", "#{key[4]}_#{vid["d"]}" => "63",
    "#{key[5]}_answer_71" => "1", "#{key[5]}_answer_72" => "1", "#{key[5]}_answer_73" => "0",
    "#{key[6]}_answer_81" => "801", "#{key[6]}_answer_82" => "802",
    key[7] => "5.2", key[8] => "<p>An essay</p>"
  }
  mixed = {
    key[0] => "22", key[1] => "32", key[2] => "blue",
    "#{key[3]}_#{vid["a"]}" => "x", "#{key[3]}_#{vid["b"]}" => "z",
    "#{key[4]}_#{vid["c"]}" => "62", "#{key[4]}_#{vid["d"]}" => "63",
    "#{key[5]}_answer_71" => "1", "#{key[5]}_answer_72" => "0", "#{key[5]}_answer_73" => "1",
    "#{key[6]}_answer_81" => "802", "#{key[6]}_answer_82" => "803",
    key[7] => "11", key[8] => "<p>Another</p>"
  }
  blank = {}
  subs = []
  subs << answer(q.generate_submission(studs[0]), right)
  subs << answer(q.generate_submission(studs[1]), mixed)
  subs << answer(q.generate_submission(studs[2]), blank)
  first = answer(q.generate_submission(studs[3]), mixed)
  subs << answer(q.generate_submission(studs[3]), right.merge(key[7] => "99"))
  # grade the essays: 4, 1 (full and partial credit)
  [[subs[0], 4], [subs[1], 1]].each do |s, pts|
    s.update_scores("context_id" => c.id, "override_scores" => true, "context_type" => "Course", "submission_version_number" => s.version_number,
                    "question_score_#{qq[8].id}" => pts)
  end
  { course: c.id, teacher: t.pseudonyms.first.id, quiz: q.id, section2: sec2.id, first_attempt: first.id }
end
puts "SEED" + JSON.generate({ rails: twin(account, "R"), rust: twin(account, "S") })
