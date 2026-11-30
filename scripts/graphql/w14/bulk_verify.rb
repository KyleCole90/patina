# frozen_string_literal: true
# DB parity for the inbox mutation twins (conversations, participants,
# messages, message participants, stream items, notifications).
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  since = Time.parse(e["since"])
  names = { e["teacher_id"] => "teacher", e["s1_id"] => "s1", e["s2_id"] => "s2", e["admin_id"] => "admin" }
  uid = ->(id) { names[id] || id.to_s }
  user_ids = names.keys
  convs = Conversation.joins(:conversation_participants).where(conversation_participants: { user_id: user_ids })
                      .where("conversations.updated_at > ? OR conversations.id = ?", since, e["conv_id"]).distinct.order(:id)
  convs.map do |c|
    parts = c.conversation_participants.order(:user_id).map do |p|
      [uid.call(p.user_id), p.workflow_state, p.message_count, p.label, p.tags, p.last_message_at.present?,
       p.visible_last_authored_at.present?, p.has_attachments, p.private_hash.present?, p.root_account_ids]
    end
    msgs = c.conversation_messages.order(:id).map do |m|
      mps = m.conversation_message_participants.order(:user_id).map { |mp| [uid.call(mp.user_id), mp.workflow_state, mp.tags] }
      [uid.call(m.author_id), m.body, m.generated, m.automated, m.forwarded_message_ids.present?,
       m.context_type, m.has_attachments, m.root_account_ids, mps]
    end
    [c.subject, c.context_type, c.private_hash.present?, c.tags, c.root_account_ids, c.has_attachments, parts, msgs]
  end.then do |cs|
    {
      convs: cs.sort_by(&:inspect),
      batches: ConversationBatch.where(user_id: user_ids).order(:id).map { |b| [b.workflow_state, b.tags, b.group, b.recipient_ids.size] },
      jobs: ConversationBatch.where(user_id: user_ids).order(:id).map do |b|
        Delayed::Job.where("tag LIKE 'ConversationBatch%'").where("handler LIKE ?", "%#{b.id}%").pluck(:tag, :queue)
      end,
      stream_items: StreamItem.where(asset_type: "Conversation", asset_id: convs.map(&:id)).count,
      messages: Message.where(user_id: user_ids).where("created_at > ?", since).pluck(:notification_name).sort,
      unread: User.where(id: user_ids).order(:id).map { |u| [uid.call(u.id), u.unread_conversations_count] }
    }
  end
end

def ids_free(x)
  case x
  when Hash then x.transform_values { |v| ids_free(v) }
  when Array then x.map { |v| ids_free(v) }
  when String then x.gsub(/\b(course|group)_\d+/, '\\1_N')
  else x
  end
end
r = ids_free(state(setup["rails"]))
u = ids_free(state(setup["rust"]))
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} (#{Array(r[k]).size})"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r[k].inspect}\n  rust : #{u[k].inspect}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
Setting.remove("max_group_conversation_size")
exit(bad.zero? ? 0 : 1)
