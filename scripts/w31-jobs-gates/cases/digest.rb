require "/gate/case_helper"
# DelayedMessage.summarize: the digest's from_name comes from the root
# account's outgoing_email_default_name, else outgoing_mail.yml default_name.
gate_case do
  course = Course.find(W[:course])
  s1 = User.find(W[:s1])
  if defined?(DIGEST_SENDER)
    root = course.root_account
    root.settings[:outgoing_email_default_name] = DIGEST_SENDER
    root.save!
  end
  cc = s1.communication_channels.where(path_type: "email").first
  n = Notification.find_or_create_by!(name: "New Announcement", category: "Announcement")
  dm = DelayedMessage.create!(notification: n, context: Announcement.find(W[:ann]), communication_channel: cc,
                              frequency: "daily", workflow_state: "pending", summary: "news summary",
                              name_of_topic: "news", link: "http://localhost/courses/#{course.id}/announcements",
                              root_account_id: course.root_account_id, send_at: 1.minute.ago)
  DelayedMessage.delay.summarize([dm.id])
end
