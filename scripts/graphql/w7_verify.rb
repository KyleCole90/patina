# frozen_string_literal: true

# Compares the twin users' rows after the diff: prints PASS/FAIL per pair.
fx = JSON.parse(ENV.fetch("FIXTURES_JSON"))
%w[fresh prefs].each do |k|
  r = User.find(fx["#{k}_r"]["user_id"])
  u = User.find(fx["#{k}_u"]["user_id"])
  same = r.read_attribute_before_type_cast("preferences") == u.read_attribute_before_type_cast("preferences")
  puts "#{same ? 'PASS' : 'FAIL'}  db preferences #{k}: #{r.read_attribute_before_type_cast('preferences').inspect} vs #{u.read_attribute_before_type_cast('preferences').inspect}"
end
cols = %w[expanded preferred_language sort_order summary_enabled workflow_state unread_entry_count subscribed]
%w[topic locked nopart].each do |k|
  [fx["teacher"]["user_id"], fx["student"]["user_id"]].each do |uid|
    r = DiscussionTopicParticipant.where(discussion_topic_id: fx["#{k}_r"], user_id: uid).pluck(*cols)
    u = DiscussionTopicParticipant.where(discussion_topic_id: fx["#{k}_u"], user_id: uid).pluck(*cols)
    puts "#{r == u ? 'PASS' : 'FAIL'}  db participant #{k} user #{uid}: #{r.inspect} vs #{u.inspect}"
  end
end
