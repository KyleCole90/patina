# frozen_string_literal: true
# DB parity verification for Wave 13 subscribeToDiscussionTopic.
require "json"

setup = JSON.parse(File.read(ARGV[0]))

def snapshot(env)
  %w[topic_id held_id ann_id].product(%w[student_id teacher_id]).to_h do |t, u|
    tp = DiscussionTopicParticipant.find_by(discussion_topic_id: env[t], user_id: env[u])
    ["#{t}/#{u}", tp && tp.attributes.slice("subscribed", "workflow_state", "unread_entry_count", "sort_order", "summary_enabled")]
  end
end

r = snapshot(setup["rails"])
u = snapshot(setup["rust"])
if r != u
  warn "DB DIFF:\n  RAILS: #{r.inspect}\n  RUST : #{u.inspect}"
  exit 1
end
puts "DB ROWS: equal (#{r.inspect})"
