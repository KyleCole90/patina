# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Grade callbacks", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
out[:section] = course.default_section.id
course.create_late_policy!(missing_submission_deduction_enabled: true, missing_submission_deduction: 25,
                           late_submission_deduction_enabled: true, late_submission_deduction: 10,
                           late_submission_minimum_percent: 0, late_submission_interval: "day")
quiz = course.quizzes.create!(title: "Graded", quiz_type: "assignment")
quiz.quiz_questions.create!(position: 1, saving_user: users[:t], question_data: {
  question_name: "Question", question_text: "Y?", question_type: "true_false_question", points_possible: 4,
  answers: [{ id: 11, text: "True", weight: 100 }, { id: 12, text: "False", weight: 0 }]
})
quiz.generate_quiz_data
quiz.publish!
out[:graded] = quiz.id
sub = quiz.generate_submission(users[:s])
sub.update!(workflow_state: "complete", score: 4, kept_score: 4, finished_at: Time.utc(2026, 5, 2))
other = course.quizzes.create!(title: "Other", quiz_type: "practice_quiz")
other.publish!
out[:other] = other.id
mod = course.context_modules.create!(name: "Links")
tag = mod.add_item(type: "quiz", id: other.id)
tag.destroy
ContentTag.create!(context: course, content: other, tag_type: "generic", title: "Other link")
rubric = course.rubrics.create!(title: "Quiz rubric", user: users[:t],
                                data: [{ points: 4, description: "Work", id: "c1",
                                         ratings: [{ points: 4, description: "Full", id: "r1" },
                                                   { points: 0, description: "None", id: "r2" }] }])
rubric.associate_with(quiz.assignment, course, purpose: "grading", use_for_grading: false)
ContentTag.create!(context: course, content: quiz.assignment, tag_type: "generic", title: "Other assignment link")
puts out.to_json
