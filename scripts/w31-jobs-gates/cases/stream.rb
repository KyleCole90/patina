require "/gate/case_helper"
gate_case do
  StreamItemInstance.delete_all
  StreamItem.delete_all
  course = Course.find(W[:course])
  s1 = User.find(W[:s1]); s2 = User.find(W[:s2])
  Announcement.find(W[:ann]).delay.create_stream_items
  DiscussionTopic.find(W[:topic]).delay.create_stream_items
  DiscussionEntry.find(W[:entry]).delay.create_stream_items
  SubmissionComment.find(W[:comment]).delay.create_stream_items
  AssessmentRequest.find(W[:areq]).delay.create_stream_items
  Collaboration.find(W[:collab]).delay.create_stream_items
  WebConference.find(W[:conf]).delay.create_stream_items
  ConversationMessage.find(W[:cmsg]).delay.create_stream_items
  StreamItem.delay.generate_or_update(Conversation.find(W[:conv]))
  m = Mention.create!(discussion_entry: DiscussionEntry.find(W[:entry]), user: s2, root_account_id: course.root_account_id)
  m.delay.create_stream_items
  n = Notification.find_or_create_by!(name: "New Announcement", category: "Announcement")
  msg = Message.new(user: s1, to: "dashboard", subject: "Welcome", body: "hello class", notification: n,
                    notification_name: "New Announcement", context: Announcement.find(W[:ann]), path_type: "summary",
                    root_account_id: course.root_account_id)
  msg.save!
  StreamItemInstance.delete_all
  StreamItem.delete_all
  msg.delay.create_stream_items
  Announcement.find(W[:ann]).delay.generate_stream_items([s1])
  DiscussionTopic.find(W[:topic]).delay.generate_stream_items([s1, s2])
  AssessmentRequest.find(W[:areq]).delay.generate_stream_items([s2])
  Submission.find(W[:sub]).delay.generate_stream_items([s1])
  StreamItemCache.delay.invalidate_all_recent_stream_items([s1.id, s2.id], "Course", course.id)
end
