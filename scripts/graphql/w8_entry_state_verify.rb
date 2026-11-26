# frozen_string_literal: true
# Compares participant rows the twin users ended with after w8_entry_state.py.
s = JSON.parse(File.read(ARGV[0]))
rows = %w[rails rust].map do |side|
  e = s[side]
  users = %w[teacher student].map { |w| e["#{w}_id"] }
  entries = %w[e1 e2 e_del e_flat].map { |k| e["#{k}_id"] }
  dep = DiscussionEntryParticipant.where(user_id: users).order(:discussion_entry_id, :user_id).map do |p|
    [entries.index(p.discussion_entry_id), users.index(p.user_id), p.workflow_state, p.forced_read_state, p.rating, p.read_at.nil?, p.created_at == p.updated_at]
  end
  topics = [e["topic_id"], e["not_threaded_topic_id"]]
  dtp = DiscussionTopicParticipant.where(user_id: users, discussion_topic_id: topics).order(:discussion_topic_id, :user_id).map do |p|
    [topics.index(p.discussion_topic_id), users.index(p.user_id), p.workflow_state, p.unread_entry_count, p.subscribed, p.sort_order, p.summary_enabled, p.expanded]
  end
  agg = DiscussionEntry.where(id: entries).order(:id).map { |x| [entries.index(x.id), x.rating_count, x.rating_sum] }
  jobs = Delayed::Job.where(singleton: topics.map { |t| "materialized_discussion:#{t}" }).map { |j| [topics.index(j.singleton.split(":").last.to_i), j.tag, j.queue, j.priority, j.max_attempts] }.sort
  [dep, dtp, agg, jobs]
end
rows[0].zip(rows[1]).each_with_index do |(a, b), i|
  a.zip(b).each { |x, y| puts "ROW#{i} #{(x == y) ? "same" : "DIFF"} rails=#{x.inspect} rust=#{y.inspect}" }
  puts "ROW#{i} count rails=#{a.size} rust=#{b.size}"
end
