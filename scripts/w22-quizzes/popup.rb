# frozen_string_literal: true

root = Account.default
course = Course.create!(name: "Quiz archives", account: root, workflow_state: "available")
out = { root: root.id, course: course.id }
users = {}
%i[t s o].each do |role|
  user = users[role] = User.create!(name: "Quiz #{role}", workflow_state: "registered")
  out[:"#{role}_p"] = user.pseudonyms.create!(unique_id: "#{SecureRandom.hex(10)}@example.com", account: root).id
  course.enroll_teacher(user, enrollment_state: "active") if role == :t
  course.enroll_student(user, enrollment_state: "active") if role == :s
end
quiz = course.quizzes.create!(title: "Popup", quiz_type: "practice_quiz")
quiz.publish!
out[:quiz] = quiz.id
sub = quiz.generate_submission(users[:s])
out[:token] = sub.validation_token
store = EnhancedCookieStore.new(Rails.application, Rails.application.config.session_options.merge(secret: ENV.fetch("CANVAS_SESSION_SECRET")))
value = store.send(:marshal, { "lockdown_browser_popup" => true })
out[:cookie] = "_normandy_session=#{Rack::Utils.escape(value)}"
puts out.to_json
