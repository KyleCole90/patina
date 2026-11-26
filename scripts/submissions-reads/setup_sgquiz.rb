# Seeds canvas_test_$SLOT for speed_grader.json on classic quiz assignments.
# Prints one JSON line of ids/tokens.
require "json"

root = Account.default
tag = SecureRandom.hex(4)

def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}")
  [u, u.access_tokens.create!(developer_key: DeveloperKey.default, purpose: "t").full_token]
end

teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Sam One", tag)
s2, = mk(root, "Sue Two", tag)
s3, = mk(root, "Sid Three", tag)
ta, tta = mk(root, "Tad Assistant", tag)
course = root.courses.create!(name: "SG quiz #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
sec2 = course.course_sections.create!(name: "Two")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
course.enroll_student(s3, enrollment_state: "active", section: sec2)
course.enroll_ta(ta, enrollment_state: "active", section: sec2, limit_privileges_to_course_section: true)

# the spec's shape: two graded attempts, the first finished a week ago
a1 = course.assignments.create!(name: "Quiz", points_possible: 10, submission_types: "online_quiz", due_at: 3.days.ago)
q1 = Quizzes::Quiz.where(assignment_id: a1).first
2.times do |i|
  qs = q1.generate_submission(s1)
  opts = (i == 0) ? { finished_at: (Time.zone.today - 7) + 30.minutes } : {}
  Quizzes::SubmissionGrader.new(qs).grade_submission(opts)
end
q1.generate_submission(s3) # started, not finished

# a quiz with a question, anonymous submissions, one completed attempt
a2 = course.assignments.create!(name: "Quiz 2", points_possible: 5, submission_types: "online_quiz")
q2 = Quizzes::Quiz.where(assignment_id: a2).first
q2.quiz_questions.create!(question_data: { name: "q", points_possible: 5, question_type: "essay_question", question_text: "why?" })
q2.generate_quiz_data
q2.update!(workflow_state: "available", anonymous_submissions: true)
qs = q2.generate_submission(s2)
qs.complete
a2.grade_student(s1, grade: 4, grader: teacher)

puts({ course: course.id, a1: a1.id, a2: a2.id, s1: s1.id, s3: s3.id,
       teacher: tt, ta: tta, t1: }.to_json)
