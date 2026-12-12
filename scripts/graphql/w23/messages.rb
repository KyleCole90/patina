# frozen_string_literal: true

# Use a fresh copy of the discussion fixture.
require "json"
seed = JSON.parse(File.read(ARGV.fetch(0)))
course = Course.find(seed.fetch("course"))
teacher = Pseudonym.find(seed.fetch("teacher_pid")).user
student = User.find(seed.fetch("student_id"))
attachment = teacher.attachments.create!(uploaded_data: StringIO.new("Hello"), filename: "hello.txt", display_name: "Hello.txt")
conversations = 2.times.map do |n|
  conversation = Conversation.initiate([teacher, student], false, context_type: "Course", context_id: course.id, subject: "Read #{n}")
  message = conversation.add_message(teacher, "First")
  message.attachment_associations.create!(attachment:)
  message.update_columns(has_attachments: true)
  participant = student.all_conversations.find_by!(conversation_id: conversation.id)
  participant.update!(workflow_state: "read")
  participant.update(subscribed: false) if n.zero?
  conversation.add_message(teacher, "Next")
  conversation
end
media = MediaObject.create!(media_id: "m-abc", media_type: "video", user: teacher, context: teacher, root_account: Account.default)
seed.merge!(teacher_id: teacher.id, conversations: conversations.map(&:id), message_attachment: attachment.id,
            media_comment: media.media_id, message: conversations.first.conversation_messages.first.id)
File.write(ARGV.fetch(0), JSON.generate(seed))
