# Seeds canvas_test_$SLOT: graded quiz submissions for grade_student quiz parity.
# Each case gets a twin (one per server) so both start from the same state.
require "json"
root = Account.default
tag = SecureRandom.hex(4)
def mk(root, name, tag)
  u = User.create!(name:, short_name: name.split.first, workflow_state: "registered")
  [u, root.pseudonyms.create!(user: u, unique_id: "#{name.parameterize}-#{tag}").id]
end
teacher, tp = mk(root, "Tess Teacher", tag)
course = root.courses.create!(name: "QZ #{tag}", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
def quiz(course, title, policy: nil, essay: false)
  q = course.quizzes.create!(title:, points_possible: 50, quiz_type: "assignment", workflow_state: "available",
                             scoring_policy: policy, allowed_attempts: policy ? 3 : 1)
  if essay
    q.quiz_questions.create!(question_data: { name: "e", points_possible: 10, question_type: "essay_question", question_text: "why" })
    q.generate_quiz_data
  end
  q.save!
  q
end
plain = quiz(course, "plain")
essay = quiz(course, "essay", essay: true)
high = quiz(course, "high", policy: "keep_highest")
out = { root: root.id, course: course.id, teacher: tp, plain: plain.assignment_id, essay: essay.assignment_id, high: high.assignment_id }
%w[a b].each do |side|
  sp, = mk(root, "Pat #{side}", tag); course.enroll_student(sp, enrollment_state: "active")
  qs = plain.generate_submission(sp); Quizzes::SubmissionGrader.new(qs).grade_submission
  se, = mk(root, "Eve #{side}", tag); course.enroll_student(se, enrollment_state: "active")
  qs = essay.generate_submission(se); qs.complete!({ "question_#{essay.quiz_questions.first.id}" => "Essay Response!" })
  sh, = mk(root, "Hal #{side}", tag); course.enroll_student(sh, enrollment_state: "active")
  2.times { qs = high.generate_submission(sh); Quizzes::SubmissionGrader.new(qs).grade_submission }
  out["plain_#{side}"] = sp.id; out["essay_#{side}"] = se.id; out["high_#{side}"] = sh.id
end
puts out.to_json
