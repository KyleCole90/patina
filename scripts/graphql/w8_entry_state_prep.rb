# frozen_string_literal: true
# Gives the twin topics a materialized view row, as viewing a topic does.
s = JSON.parse(File.read(ARGV[0]))
%w[rails rust].each { |side| DiscussionTopic::MaterializedView.for(DiscussionTopic.find(s[side]["topic_id"])) }
