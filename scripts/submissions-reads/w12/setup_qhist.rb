# Seeds canvas_test_$SLOT: classic quizzes with graded attempts, for
# submission_history on quiz submissions. Prints one JSON line.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tt = mk(root, "Tess Teacher", tag)
s1, t1 = mk(root, "Sam One", tag)
s2, t2 = mk(root, "Sue Two", tag)
s3, = mk(root, "Sid Three", tag)
course = root.courses.create!(name: "QH #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
[s1, s2, s3].each { |s| course.enroll_student(s, enrollment_state: "active") }
q = course.quizzes.create!(title: "Q", quiz_type: "assignment", allowed_attempts: 3)
q.quiz_questions.create!(question_data: { name: "q1", points_possible: 2, question_type: "multiple_choice_question",
  answers: [{ id: 1, text: "a", weight: 100 }, { id: 2, text: "b", weight: 0 }] })
q.quiz_questions.create!(question_data: { name: "q2", points_possible: 3, question_type: "essay_question", question_text: "why" })
q.generate_quiz_data
q.workflow_state = "available"
q.save!
a = q.assignment
qq = q.quiz_questions.order(:id).to_a
2.times do |i|
  qs = q.generate_submission(s1)
  qs.submission_data = { "question_#{qq[0].id}" => (i == 0 ? "2" : "1"), "question_#{qq[1].id}" => "<p>because #{i}</p>" }
  Quizzes::SubmissionGrader.new(qs).grade_submission
end
qs = q.generate_submission(s2)
Quizzes::SubmissionGrader.new(qs).grade_submission
q.generate_submission(s3) # untaken
sub1 = a.submissions.find_by(user: s1)
puts({ course: course.id, a: a.id, s1: s1.id, s2: s2.id, s3: s3.id, sub1: sub1.id,
       teacher: tt, t1:, t2: }.to_json)
