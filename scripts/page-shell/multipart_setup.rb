# Gate 1 setup for multipart bodies: a course, a teacher, an outsider,
# a topic, and API tokens. Prints one JSON line.
require "json"
course = Course.create!(name: "multipart", workflow_state: "available")
teacher = User.create!(name: "mp teacher")
tp = teacher.pseudonyms.create!(unique_id: "mp-t-#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
course.enroll_teacher(teacher, enrollment_state: "active")
outsider = User.create!(name: "mp outsider")
op = outsider.pseudonyms.create!(unique_id: "mp-o-#{SecureRandom.hex(4)}@example.com", password: "asdfasdf1", password_confirmation: "asdfasdf1", account: Account.default)
topic = course.discussion_topics.create!(title: "mp topic", message: "hi", user: teacher)
puts({
  course: course.id, topic: topic.id,
  teacher_token: tp.id,
  outsider_token: op.id,
}.to_json)
