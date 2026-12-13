# frozen_string_literal: true

# Notifications, channels and topics for the wave 24 broadcast cases, on top
# of the w23 fixture (gx_5.json).
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
student = User.find(seed.fetch("student_id"))
{ "New Discussion Entry" => "DiscussionEntry", "Announcement Reply" => "Announcement Reply",
  "Discussion Mention" => "DiscussionMention", "New Discussion Topic" => "Discussion",
  "New Announcement" => "Announcement", "Announcement Created By You" => "Announcement Created By You" }.each do |name, cat|
  Notification.find_or_create_by!(name:) { |n| n.category = cat }
end
mentionee = User.create!(name: "Mentioned Person", short_name: "Menny", workflow_state: "registered")
mentionee.pseudonyms.create!(unique_id: "menny@example.com", account: course.root_account)
course.enroll_student(mentionee, enrollment_state: "active")
daily = User.create!(name: "Daily Reader", workflow_state: "registered")
daily.pseudonyms.create!(unique_id: "daily@example.com", account: course.root_account)
course.enroll_student(daily, enrollment_state: "active")
outsider = User.create!(name: "Not Enrolled", workflow_state: "registered")
[teacher, student, mentionee, daily, outsider].each_with_index do |u, i|
  u.communication_channels.create!(path: "w24n#{i}@example.com").confirm! if u.communication_channels.empty?
end
cc = daily.communication_channels.first
np = NotificationPolicy.find_or_initialize_by(notification: Notification.find_by(name: "Discussion Mention"), communication_channel: cc)
np.update!(frequency: "daily")
topic = course.discussion_topics.create!(title: "Mention topic", message: "hi", user: teacher, discussion_type: "threaded")
anon = course.discussion_topics.create!(title: "Anon mention topic", message: "hi", user: teacher, discussion_type: "threaded", anonymous_state: "full_anonymity")
seed["mention_topic"] = topic.id
seed["anon_topic"] = anon.id
seed["mentionee"] = mentionee.id
seed["daily"] = daily.id
seed["outsider_user"] = outsider.id
File.write(ARGV.fetch(0), JSON.generate(seed))
