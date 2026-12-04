# frozen_string_literal: true
# Gate 1 fixtures for executor projections: __typename on an abstract
# field and the __type root field.
require "json"
tag = "w17px_#{Time.now.to_i}_#{rand(100_000)}"
mk = lambda do |name|
  u = User.create!(name: "#{tag} #{name}")
  p = u.pseudonyms.create!(unique_id: "#{tag}_#{name}@example.com", account: Account.default)
  [u, p]
end
teacher, tp = mk.call("teacher")
student, sp = mk.call("student")
_, op = mk.call("outsider")
course = Course.create!(name: tag, account: Account.default, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
topic = course.discussion_topics.create!(title: "#{tag} t", message: "x", user: teacher)
topic.discussion_topic_participants.find_or_create_by!(user: student)
puts JSON.generate("course" => course.id, "topic" => topic.id, "teacher_pid" => tp.id, "student_pid" => sp.id, "outsider_pid" => op.id)
