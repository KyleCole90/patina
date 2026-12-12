# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz menus", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
course.conditional_release = true
course.save!
tool = course.context_external_tools.new(name: "Question tools", domain: "example.com",
                                         consumer_key: "quizkey", shared_secret: "quizsecret")
tool.quiz_menu = { url: "https://example.com/course", text: "Quiz & test" }
tool.save!
quiz = course.quizzes.create!(title: "Rule trigger", quiz_type: "assignment")
quiz.publish!
out[:quiz] = quiz.id
other = course.assignments.create!(title: "Released", points_possible: 10)
rule = ConditionalRelease::Rule.create!(course: course, trigger_assignment: quiz.assignment)
range = rule.scoring_ranges.create!(lower_bound: 0.0, upper_bound: 1.0)
set = range.assignment_sets.create!
set.assignment_set_associations.create!(assignment: other)
practice = course.quizzes.create!(title: "No rule", quiz_type: "practice_quiz")
practice.publish!
out[:practice] = practice.id
sub = practice.generate_submission(users[:s])
sub.update_columns(score_before_regrade: 1.0, kept_score: 2.0)
puts out.to_json
