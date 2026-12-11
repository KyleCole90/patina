# frozen_string_literal: true
# w22 graphql gate 1, part 3: a conversation whose users have Gravatar and
# external avatars, with avatars on for the root account.
require "json"
gx = JSON.parse(File.read(ARGV[0]))
teacher = Pseudonym.find(gx["teacher_pid"]).user
student = Pseudonym.find(gx["student_pid"]).user
root = Account.default
root.enable_service(:avatars)
root.settings[:avatars] = "enabled"
root.save!
teacher.update!(avatar_image_source: "external", avatar_image_url: "https://example.com/t.png", avatar_state: "approved")
student.communication_channels.create!(path: "w22student@example.com", path_type: "email", workflow_state: "active")
student.update!(avatar_image_source: "gravatar", avatar_image_url: nil, avatar_state: "approved")
conv = Conversation.initiate([teacher, student], false)
conv.add_message(teacher, "hello from w22")
conv.add_message(student, "reply from w22")
gx["conversation"] = conv.id
gx["teacher_id"] = teacher.id
File.write(ARGV[1], JSON.generate(gx))
