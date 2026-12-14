# frozen_string_literal: true

# Wave 25 UpdateDiscussionTopic fixtures, on top of w22/seed.rb and
# w23/seed.rb (ARGV[0] is their JSON, extended in place).
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
student = User.find(seed.fetch("student_id"))
{ "New Discussion Topic" => "Discussion", "New Announcement" => "Announcement",
  "Announcement Created By You" => "Announcement Created By You" }.each do |name, cat|
  Notification.find_or_create_by!(name:) { |n| n.category = cat }
end
[teacher, student].each_with_index do |u, i|
  u.communication_channels.create!(path: "w25n#{i}@example.com").confirm! if u.communication_channels.empty?
end
mk = ->(attrs) { course.discussion_topics.create!({ user: teacher, message: "<p>body</p>", discussion_type: "threaded" }.merge(attrs)) }
seed["pub_u"] = mk.call(title: "Unpublished", workflow_state: "unpublished").id
seed["pub_ud"] = mk.call(title: "Unpublished later", workflow_state: "unpublished", delayed_post_at: "2027-01-01T00:00:00Z").id
seed["pub_lock"] = mk.call(title: "Unpublished locked", workflow_state: "unpublished", lock_at: "2026-01-01T00:00:00Z").id
replied = mk.call(title: "Replied")
replied.discussion_entries.create!(user: student, message: "student reply")
seed["replied"] = replied.id
seed["section"] = course.default_section.id
seed["ann1"] = course.announcements.create!(title: "Ann", message: "<p>ann</p>", user: teacher).id
category = course.group_categories.create!(name: "W25 sets")
group = course.groups.create!(name: "W25 group", group_category: category)
group.add_user(student, "accepted")
seed["gcat"] = category.id
seed["group_id"] = group.id
seed["gtopic"] = group.discussion_topics.create!(title: "Group topic", message: "<p>g</p>", user: teacher, discussion_type: "threaded").id
locked_course = Course.create!(name: "W25 locked", account: course.root_account, workflow_state: "available")
locked_course.enroll_teacher(teacher, enrollment_state: "active")
locked_course.enroll_student(student, enrollment_state: "active")
locked_course.lock_all_announcements = true
locked_course.save!
seed["locked_course"] = locked_course.id
seed["ann_locked"] = locked_course.announcements.create!(title: "Locked ann", message: "<p>l</p>", user: teacher).id
File.write(ARGV.fetch(0), JSON.generate(seed))
