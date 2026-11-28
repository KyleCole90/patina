# frozen_string_literal: true
# Verify DB state parity after Update/Delete/Restore discussion entry mutations.
require "json"

s = JSON.parse(File.read(ARGV[0]))

def snapshot(env)
  umap = { env["teacher_id"] => :teacher, env["student_id"] => :student, env["outsider_id"] => :outsider }
  dt = DiscussionTopic.find(env["topic_id"])
  entries = %w[e1_id e2_id e3_id].to_h do |ek|
    e = DiscussionEntry.find(env[ek])
    [ek, {
      msg: e.message,
      ws: e.workflow_state,
      deleted_at: !e.deleted_at.nil?,
      att: !e.attachment_id.nil?,
      quoted: e.quoted_entry_id == env["e1_id"] ? :e1 : e.quoted_entry_id,
      pin_type: e.pin_type,
      pinned_by: umap[e.pinned_by_id],
      editor: umap[e.editor_id],
      edited: !e.edited_at.nil?,
      versions: e.discussion_entry_versions.order(:version).map { |v| [v.version, umap[v.user_id], v.message] }
    }]
  end
  dtps = dt.discussion_topic_participants.order(:user_id).map do |p|
    [umap[p.user_id], p.unread_entry_count, p.workflow_state, p.subscribed]
  end
  { entries: entries, dtps: dtps, ordered_pinned_posts: dt.ordered_pinned_posts }
end

rs = snapshot(s["rails"])
us = snapshot(s["rust"])
if rs == us
  puts "DB ROWS: equal"
  exit 0
else
  puts "DB ROWS: differ"
  puts "  RAILS: #{rs.inspect}"
  puts "  RUST : #{us.inspect}"
  exit 1
end
