require "/gate/case_helper"
gate_case do
  root = Account.default
  course = Course.find(W[:course])
  teacher = User.find(W[:teacher]); s1 = User.find(W[:s1]); s2 = User.find(W[:s2])
  cp = ConversationParticipant.find_by!(conversation_id: W[:conv], user_id: teacher.id)
  cp.delay(strand: "add_message_#{cp.global_conversation_id}")
    .process_new_message([teacher, "follow-up note", { root_account_id: root.id }], [s1], [], ["course_#{course.id}"])
  ActiveRecord::Base.connection.execute(<<~SQL)
    INSERT INTO public.inbox_settings (user_id, use_out_of_office, out_of_office_first_date, out_of_office_last_date,
      out_of_office_subject, out_of_office_message, root_account_id, created_at, updated_at)
    VALUES ('#{s2.id}', true, '2026-06-01', '2026-06-30', 'Away', 'Back in July', #{root.id}, now(), now())
  SQL
  cmsg = ConversationMessage.find(W[:cmsg])
  cmsg.delay(priority: Delayed::LOW_PRIORITY, n_strand: ["inbox_auto_response", cmsg.id])
      .trigger_out_of_office_auto_responses([s1.id, s2.id], cmsg.created_at, teacher, course.id, "Course", root.id)
  cc = s1.communication_channels.create!(path: "5551234567@txt.example.com", path_type: "email")
  cc.delay.send_otp_via_sms_gateway!("Your code is 123456")
end
