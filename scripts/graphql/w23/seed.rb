# frozen_string_literal: true

# Extend w22/seed.rb's fixture with file, reply and override cases.
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
student = User.find(seed.fetch("student_id"))
file = course.attachments.create!(uploaded_data: StringIO.new("existing"), filename: "existing.txt", display_name: "existing.txt")
topic = course.discussion_topics.create!(title: "Existing file", message: "body", user: teacher, attachment: file, discussion_type: "threaded")
seed["file_topic"] = topic.id
seed["file_id"] = file.id
replied = course.discussion_topics.create!(title: "With reply", message: "body", user: teacher, discussion_type: "threaded")
replied.discussion_entries.create!(user: student, message: "first")
seed["reply_topic"] = replied.id
assignment = DiscussionTopic.find(seed.fetch("g6")).assignment
override = assignment.assignment_overrides.create!(title: "individual", set_type: "ADHOC")
override.assignment_override_students.create!(user: student)
seed["override"] = override.id
File.write(ARGV.fetch(0), JSON.generate(seed))
