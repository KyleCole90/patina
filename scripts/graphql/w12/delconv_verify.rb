# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  since = Time.zone.parse(e["since"])
  names = { e["teacher_id"] => "teacher", e["s1_id"] => "s1", e["s2_id"] => "s2", e["course_id"] => "course" }
  %w[c1_id c2_id c3_id].each { |k| names[e[k]] = k }
  norm = ->(str) { str.to_s.gsub(/\b(teacher|s1|s2) [ru]\b/, "\\1 X").gsub(/\d{4}-\d\d-\d\d[ T][\d:.]+( ?Z|UTC)?/, "T").gsub(/\b\d+\b/) { |d| names[d.to_i] || "N" } }
  convs = Conversation.where(id: [e["c1_id"], e["c2_id"], e["c3_id"]]).order(:id).map do |c|
    parts = c.conversation_participants.order(:user_id).map do |p|
      [names[p.user_id], p.workflow_state, p.message_count, p.label, p.tags.map { |t| t.sub("course_#{e["course_id"]}", "course") }, p.last_message_at.present?, p.last_authored_at.present?,
       p.visible_last_authored_at.present?, p.has_attachments, p.has_media_objects, p.updated_at.nil? || p.updated_at > since]
    end
    mps = ConversationMessageParticipant.joins(:conversation_message).where(conversation_messages: { conversation_id: c.id })
                                        .order(:conversation_message_id, :user_id)
                                        .map { |mp| [mp.conversation_message.body, names[mp.user_id], mp.workflow_state, mp.deleted_at.present?, mp.tags.map { |t| t.sub("course_#{e["course_id"]}", "course") }] }
    sis = StreamItem.where(asset_type: "Conversation", asset_id: c.id).map do |si|
      [norm.call(si.read_attribute(:data)), si.updated_at > since,
       si.stream_item_instances.order(:user_id).map { |i| [names[i.user_id], i.workflow_state, i.hidden] }]
    end
    [names[c.id], c.updated_at > since, parts, mps, sis]
  end
  unread = User.where(id: [e["teacher_id"], e["s1_id"], e["s2_id"]]).order(:id).map { |u| [names[u.id], u.unread_conversations_count] }
  { convs:, unread: }
end

r = state(setup["rails"])
u = state(setup["rust"])
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} (#{r[k].size})"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r[k].inspect}\n  rust : #{u[k].inspect}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)
