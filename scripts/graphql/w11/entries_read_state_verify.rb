# frozen_string_literal: true
# DB parity verification for Wave 11 UpdateDiscussionEntriesReadState (multi-id).
require "json"

setup = JSON.parse(File.read(ARGV[0]))

def snapshot(env)
  eids = [env["e1_id"], env["e2_id"], env["e3_id"]]
  ep = DiscussionEntryParticipant.where(discussion_entry_id: eids, user_id: env["student_id"]).order(:discussion_entry_id).map do |p|
    [eids.index(p.discussion_entry_id), p.workflow_state, p.forced_read_state]
  end
  tp = DiscussionTopicParticipant.find_by(discussion_topic_id: env["topic_id"], user_id: env["student_id"])
  { entry_participants: ep, topic_unread: tp&.unread_entry_count }
end

r = snapshot(setup["rails"])
u = snapshot(setup["rust"])
if r != u
  warn "DB DIFF:\n  RAILS: #{r.inspect}\n  RUST : #{u.inspect}"
  exit 1
end
puts "DB ROWS: equal (#{r.inspect})"
