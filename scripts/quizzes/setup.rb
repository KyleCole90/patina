# frozen_string_literal: true
# Seeds deterministic fixtures for the `quizzes` HTTP parity gate on canvas_test_$SLOT.

account = Account.default
account.settings[:ip_filters] = { "campus" => "127.0.0.1" }
account.save!

course = Course.create!(name: "Quizzes Parity Course", account:, workflow_state: "available")
course.enable_feature!(:quiz_log_auditing)
section_a = course.course_sections.create!(name: "Section A")
section_b = course.course_sections.create!(name: "Section B")

def make_user(account, name, email)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: email, account:, password: "password123", password_confirmation: "password123")
  [u, p]
end

teacher, teacher_p = make_user(account, "Quiz Teacher", "quiz_teacher_#{SecureRandom.hex(4)}@example.com")
student1, student1_p = make_user(account, "Quiz Student One", "quiz_stu1_#{SecureRandom.hex(4)}@example.com")
student2, student2_p = make_user(account, "Quiz Student Two", "quiz_stu2_#{SecureRandom.hex(4)}@example.com")
outsider, outsider_p = make_user(account, "Quiz Outsider", "quiz_out_#{SecureRandom.hex(4)}@example.com")

course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student1, enrollment_state: "active", section: section_a)
course.enroll_student(student2, enrollment_state: "active", section: section_b)
# TA limited to section A: must not reach student2 (section B)
ta_limited, ta_limited_p = make_user(account, "Quiz Section TA", "quiz_ta_#{SecureRandom.hex(4)}@example.com")
course.enroll_ta(ta_limited, enrollment_state: "active", section: section_a, limit_privileges_to_course_section: true)

# Published graded quiz with groups, questions, overrides, submissions, events
quiz_pub = course.quizzes.create!(
  title: "Published Graded Quiz",
  description: "<p>Welcome to the quiz</p>",
  quiz_type: "assignment",
  time_limit: 30,
  allowed_attempts: 2,
  scoring_policy: "keep_highest",
  shuffle_answers: false,
  show_correct_answers: true,
  access_code: "secret123",
  due_at: 2.days.from_now.change(usec: 0),
  unlock_at: 1.day.ago.change(usec: 0),
  lock_at: 3.days.from_now.change(usec: 0)
)
group1 = quiz_pub.quiz_groups.create!(name: "Group One", pick_count: 1, question_points: 2.0, position: 1)
q_mc = quiz_pub.quiz_questions.create!(
  position: 1,
  quiz_group: group1,
  question_data: {
    question_name: "Capital of France",
    question_type: "multiple_choice_question",
    question_text: "<p>What is the capital of France?</p>",
    points_possible: 2.0,
    correct_comments: "Correct secret!",
    incorrect_comments: "Wrong secret!",
    answers: [
      { id: 1001, text: "Paris", weight: 100, comments: "Yes Paris" },
      { id: 1002, text: "Lyon", weight: 0, comments: "No Lyon" }
    ]
  }
)
q_num = quiz_pub.quiz_questions.create!(
  position: 2,
  question_data: {
    question_name: "Pi approx",
    question_type: "numerical_question",
    question_text: "<p>Enter pi</p>",
    points_possible: 1.0,
    answers: [
      { id: 2001, numerical_answer_type: "precision_answer", approximate: 3.14, precision: 3, weight: 100 }
    ]
  }
)
quiz_pub.publish!

# Assignment override for section_a
ov_sec = quiz_pub.assignment.assignment_overrides.create!(
  set: section_a,
  due_at: 4.days.from_now.change(usec: 0),
  due_at_overridden: true
)

# Student1 completed submission + event
qs1 = quiz_pub.generate_submission(student1)
qs1.update_attribute(:workflow_state, "complete")
qs1.update_columns(finished_at: Time.zone.now.change(usec: 0), score: 2.0, kept_score: 2.0, quiz_points_possible: 3.0)
qs1.events.create!(attempt: qs1.attempt || 1, event_type: "session_started", event_data: { "user_agent" => "parity-test" }, created_at: Time.zone.now.change(usec: 0))

# Student2 active untaken submission (for submission_questions censoring, flag/unflag, time, events)
qs2 = quiz_pub.generate_submission(student2)

# Unpublished draft quiz (students must be refused)
quiz_draft = course.quizzes.create!(
  title: "Draft Unpublished Quiz",
  quiz_type: "practice_quiz"
)

# Survey quiz (for quizzes#index buckets + item_analysis generatable: false)
quiz_survey = course.quizzes.create!(
  title: "Course Survey",
  quiz_type: "survey"
)
quiz_survey.publish!

# Twin courses/quizzes for mutating parity tests (Rails vs Rust)
def make_write_twin(account, teacher, student1, label)
  c = Course.create!(name: "Quiz Write Twin #{label}", account:, workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student1, enrollment_state: "active")
  q = c.quizzes.create!(
    title: "Twin Quiz #{label}",
    quiz_type: "practice_quiz",
    time_limit: 20,
    allowed_attempts: 2
  )
  g = q.quiz_groups.create!(name: "Twin Group", pick_count: 1, question_points: 1.0, position: 1)
  qq1 = q.quiz_questions.create!(
    position: 1,
    question_data: {
      question_name: "Twin Q1",
      question_type: "short_answer_question",
      question_text: "<p>Say hi</p>",
      points_possible: 1.0,
      answers: [{ id: 3001, text: "hi", weight: 100 }]
    }
  )
  qq2 = q.quiz_questions.create!(
    position: 2,
    question_data: {
      question_name: "Twin Q2",
      question_type: "essay_question",
      question_text: "<p>Write</p>",
      points_possible: 1.0
    }
  )
  q.publish!
  qs = q.generate_submission(student1)
  q_del = c.quizzes.create!(title: "Disposable Quiz", quiz_type: "practice_quiz")
  {
    course_id: c.id,
    quiz_id: q.id,
    group_id: g.id,
    q1_id: qq1.id,
    q2_id: qq2.id,
    qs_id: qs.id,
    qs_token: qs.validation_token,
    q_del_id: q_del.id
  }
end

twin_rails = make_write_twin(account, teacher, student1, "Rails")
twin_rust = make_write_twin(account, teacher, student1, "Rust")

# Sync quiz_questions and assessment_questions sequences so newly created
# questions have id == assessment_question_id, exercising Rails'
# QuestionReferenceDataFixer when a fresh submission is created.
conn = ActiveRecord::Base.connection
max_q = [
  conn.select_value("SELECT last_value FROM public.quiz_questions_id_seq").to_i,
  conn.select_value("SELECT last_value FROM public.assessment_questions_id_seq").to_i
].max + 10
conn.execute("SELECT setval('public.quiz_questions_id_seq', #{max_q}, true)")
conn.execute("SELECT setval('public.assessment_questions_id_seq', #{max_q}, true)")

def make_take_twin(account, teacher, student1, student2, label)
  c = Course.create!(name: "Quiz Take Twin #{label}", account:, workflow_state: "available")
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student1, enrollment_state: "active")
  c.enroll_student(student2, enrollment_state: "active")
  q = c.quizzes.create!(
    title: "Take Twin Quiz #{label}",
    quiz_type: "practice_quiz",
    allowed_attempts: 2
  )
  qq = q.quiz_questions.create!(
    position: 1,
    question_data: {
      name: "Synced Q",
      question_type: "multiple_choice_question",
      question_text: "<p>Pick one</p>",
      points_possible: 1.0,
      answers: [
        { id: 4001, text: "A", weight: 100 },
        { id: 4002, text: "B", weight: 0 }
      ]
    }
  )
  q.publish!
  { course_id: c.id, quiz_id: q.id, question_id: qq.id }
end

take_rails = make_take_twin(account, teacher, student1, student2, "Rails")
take_rust = make_take_twin(account, teacher, student1, student2, "Rust")

# Closed grading period delete right (Quiz#due_for_any_student_in_closed_grading_period?)
gp_course = Course.create!(name: "Quizzes GP Course", account:, workflow_state: "available")
gp_course.enroll_teacher(teacher, enrollment_state: "active")
gp_course.enroll_student(student1, enrollment_state: "active")
gp_group = gp_course.grading_period_groups.create!(title: "GP Group")
gp_group.grading_periods.create!(title: "Closed", start_date: 2.years.ago, end_date: 1.year.ago, close_date: 1.year.ago)
gp_group.grading_periods.create!(title: "Open", start_date: 1.year.ago, end_date: 1.year.from_now, close_date: 1.year.from_now)
mkq = ->(title, **attrs) { q = gp_course.quizzes.create!(title:, quiz_type: "assignment", **attrs); q.publish!; q }
gpq_closed = mkq.("GP closed due", due_at: 18.months.ago.change(usec: 0))
gpq_open = mkq.("GP open due", due_at: 1.month.from_now.change(usec: 0))
gpq_nodue = mkq.("GP no due")
gpq_ov = mkq.("GP override closed", due_at: 1.month.from_now.change(usec: 0))
gpq_ov.assignment_overrides.create!(set: gp_course.default_section, due_at: 18.months.ago.change(usec: 0), due_at_overridden: true)
gpq_only = mkq.("GP only overrides", due_at: 18.months.ago.change(usec: 0), only_visible_to_overrides: true)
gpq_only.assignment_overrides.create!(set: gp_course.default_section, due_at: 1.month.from_now.change(usec: 0), due_at_overridden: true)
gp_qs = gpq_open.generate_submission(student1)
gp_fixture = {
  course_id: gp_course.id,
  qs_quiz_id: gpq_open.id,
  qs_id: gp_qs.id,
  quiz_ids: [gpq_closed, gpq_open, gpq_nodue, gpq_ov, gpq_only].map(&:id)
}

# Real graded completed submissions for quizzes#show completed results & quizzes#history
quiz_res = course.quizzes.create!(
  title: "Graded Results Quiz",
  quiz_type: "assignment",
  allowed_attempts: 2,
  scoring_policy: "keep_highest",
  show_correct_answers: true
)
qr_mc = quiz_res.quiz_questions.create!(
  position: 1,
  question_data: {
    question_name: "Results MC",
    question_type: "multiple_choice_question",
    question_text: "<p>Pick Paris</p>",
    points_possible: 2.0,
    correct_comments: "Nice job",
    answers: [
      { id: 5001, text: "Paris", weight: 100, comments: "Capital" },
      { id: 5002, text: "Lyon", weight: 0 }
    ]
  }
)
qr_sa = quiz_res.quiz_questions.create!(
  position: 2,
  question_data: {
    question_name: "Results SA",
    question_type: "short_answer_question",
    question_text: "<p>Say hello</p>",
    points_possible: 1.0,
    answers: [{ id: 5003, text: "hello", weight: 100 }]
  }
)
qr_num = quiz_res.quiz_questions.create!(
  position: 3,
  question_data: {
    question_name: "Results Num",
    question_type: "numerical_question",
    question_text: "<p>Enter 42</p>",
    points_possible: 1.0,
    answers: [{ id: 5004, numerical_answer_type: "exact_answer", exact: 42.0, margin: 0.5, weight: 100 }]
  }
)
quiz_res.publish!
qs_res = quiz_res.generate_submission(student1)
qs_res.submission_data = {
  "question_#{qr_mc.id}" => "5001",
  "question_#{qr_sa.id}" => "wrong",
  "question_#{qr_num.id}" => "42"
}
Quizzes::SubmissionGrader.new(qs_res).grade_submission
qs_res.reload

quiz_res_hidden = course.quizzes.create!(
  title: "Hidden Results Quiz",
  quiz_type: "practice_quiz",
  allowed_attempts: 1,
  hide_results: "always",
  show_correct_answers: false
)
qrh_mc = quiz_res_hidden.quiz_questions.create!(
  position: 1,
  question_data: {
    question_name: "Secret Hidden Q",
    question_type: "multiple_choice_question",
    question_text: "<p>Secret question body</p>",
    points_possible: 1.0,
    answers: [
      { id: 5101, text: "SecretAnswerA", weight: 100 },
      { id: 5102, text: "WrongB", weight: 0 }
    ]
  }
)
quiz_res_hidden.publish!
qs_res_hidden = quiz_res_hidden.generate_submission(student1)
qs_res_hidden.submission_data = { "question_#{qrh_mc.id}" => "5101" }
Quizzes::SubmissionGrader.new(qs_res_hidden).grade_submission
qs_res_hidden.reload

quiz_res_pending = course.quizzes.create!(
  title: "Pending Review Quiz",
  quiz_type: "assignment",
  allowed_attempts: 1,
  show_correct_answers: true
)
qrp_essay = quiz_res_pending.quiz_questions.create!(
  position: 1,
  question_data: {
    question_name: "Essay Prompt",
    question_type: "essay_question",
    question_text: "<p>Write an essay</p>",
    points_possible: 5.0
  }
)
quiz_res_pending.publish!
qs_res_pending = quiz_res_pending.generate_submission(student1)
qs_res_pending.submission_data = { "question_#{qrp_essay.id}" => "<p>My thoughtful answer</p>" }
Quizzes::SubmissionGrader.new(qs_res_pending).grade_submission
qs_res_pending.reload

puts JSON.generate(
  course_id: course.id,
  quiz_pub_id: quiz_pub.id,
  quiz_draft_id: quiz_draft.id,
  quiz_survey_id: quiz_survey.id,
  quiz_res_id: quiz_res.id,
  quiz_res_hidden_id: quiz_res_hidden.id,
  quiz_res_pending_id: quiz_res_pending.id,
  qs_res_id: qs_res.id,
  qs_res_hidden_id: qs_res_hidden.id,
  qs_res_pending_id: qs_res_pending.id,
  group1_id: group1.id,
  q_mc_id: q_mc.id,
  q_num_id: q_num.id,
  ov_sec_id: ov_sec.id,
  qs1_id: qs1.id,
  qs2_id: qs2.id,
  qs2_token: qs2.validation_token,
  teacher_p: teacher_p.id,
  teacher_id: teacher.id,
  student1_p: student1_p.id,
  student1_id: student1.id,
  student2_p: student2_p.id,
  student2_id: student2.id,
  outsider_p: outsider_p.id,
  ta_limited_p: ta_limited_p.id,
  twin_rails:,
  twin_rust:,
  take_rails:,
  take_rust:,
  gp: gp_fixture
)
