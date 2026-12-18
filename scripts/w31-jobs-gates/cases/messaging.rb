require "/gate/case_helper"
gate_case do
  root = Account.default
  course = Course.find(W[:course])
  s1 = User.find(W[:s1]); s2 = User.find(W[:s2]); teacher = User.find(W[:teacher])
  an = AccountNotification.last
  an.update_columns(messages_sent_at: nil)
  an.delay.broadcast_messages
  cc = s2.communication_channels.first
  cc.update_columns(bounce_count: 3, last_bounce_at: 1.day.ago)
  CommunicationChannel::BulkActions::ResetBounceCounts.new(account: root).delay.reset_bounce_counts!
  FeatureFlag.insert({ context_id: root.id, context_type: "Account", feature: "discussions_reporting", state: "on", created_at: Time.now, updated_at: Time.now })
  DiscussionEntry.find(W[:entry]).delay.broadcast_report_notification("inappropriate")
  Alert.create!(context: root, recipients: [:student], criteria: [{ criterion_type: "Interaction", threshold: 7 }], repetition: nil)
  Alerts::DelayedAlertSender.delay.evaluate_courses([course.id])
end
