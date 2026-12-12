# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz editor", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
root.settings[:suppress_assignments] = true
root.save!
periods = course.grading_period_groups.create!(title: "Periods", weighted: false)
periods.grading_periods.create!(title: "First", start_date: Time.utc(2026, 1, 1), end_date: Time.utc(2026, 6, 30))
quiz = course.quizzes.create!(title: "Edit this", quiz_type: "practice_quiz")
text = '<p>Compute <span class="math_equation_latex">\(x + y\)</span><span class="hidden-readable">spoken</span></p>'
question = quiz.quiz_questions.create!(position: 1, saving_user: users[:t],
                                       question_data: { question_name: "Sum", question_type: "short_answer_question",
                                                        question_text: text, points_possible: 1,
                                                        answers: [{ id: 14, text: "yes", weight: 100 }] })
quiz.generate_quiz_data
quiz.publish!
quiz.generate_submission(users[:s])
regrade = Quizzes::QuizRegrade.create!(user: users[:t], quiz: quiz, quiz_version: quiz.version_number)
regrade.quiz_question_regrades.create!(quiz_question: question, regrade_option: "full_credit")
out[:quiz] = quiz.id
out[:bank] = question.reload.assessment_question.assessment_question_bank_id
out[:group] = course.assignment_groups.create!(name: "Second").id
calc = course.quizzes.create!(title: "Calculated", quiz_type: "practice_quiz")
calc.quiz_questions.create!(saving_user: users[:t], question_data: {
  question_name: "Variable", question_type: "calculated_question", question_text: "Find [x]", points_possible: 1,
  variables: [{ name: "x", min: "1", max: "2000", scale: 0 }], formulas: [{ formula: "x" }],
  formula_decimal_places: 0, answer_tolerance: "1%",
  answers: [{ id: 15, variables: [{ name: "x", value: "1000" }], answer: "1000", weight: 100 }]
})
out[:calc] = calc.id
equations = course.quizzes.create!(title: "Expressions", quiz_type: "practice_quiz")
formulas = ['x^2 + y^{2}', 'm_{i} = \\frac{12}{\\sqrt{x}}', '\\alpha \\times \\pi \\leq 6', '-1.4', '(x-y)', '\\sin(x)']
images = formulas.map { |f| %(<img class="equation_image" src="/equation_images/example" alt="#{f}">) }.join
equations.quiz_questions.create!(saving_user: users[:t], question_data: {
  question_name: "Read", question_type: "essay_question", question_text: "<p>#{images}</p>", points_possible: 1
})
out[:equations] = equations.id
puts out.to_json
