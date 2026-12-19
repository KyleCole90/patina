# Seed for participant_race.py: a course, a teacher, a graded-free topic with
# two entries, and N students with no discussion_topic_participants rows.
n = (ENV["RACE_STUDENTS"] || "40").to_i
account = Account.default
course = Course.create!(account:, name: "Race", workflow_state: "available")
teacher = User.create!(name: "Race Teacher")
teacher.pseudonyms.create!(unique_id: "race-teacher@example.com", account:)
course.enroll_teacher(teacher, enrollment_state: "active")
topic = course.discussion_topics.create!(title: "Race", message: "go", user: teacher, workflow_state: "active")
topic.discussion_entries.create!(message: "one", user: teacher)
topic.discussion_entries.create!(message: "two", user: teacher)
pseudonyms = (1..n).map do |i|
  u = User.create!(name: "Race Student #{i}")
  p = u.pseudonyms.create!(unique_id: "race-#{i}@example.com", account:)
  course.enroll_student(u, enrollment_state: "active")
  [u.id, p.id]
end
DiscussionTopicParticipant.where(discussion_topic_id: topic.id).where.not(user_id: teacher.id).delete_all
puts({ course: course.id, topic: topic.id, students: pseudonyms }.to_json)
