# frozen_string_literal: true
# Fixture for discussion insights (w16 media-tail): discussion_insight_spec's "should display the
# result if there is already generated insight" (insight entries hashed "hash"), and a topic with
# a completed insight and no entries. Twins a (Rails) and b (Rust). insight_cleanup.rb turns the
# flag off again.
require "json"
tag = SecureRandom.hex(4)
Account.default.enable_feature!(:discussion_insights)
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "MT16 ins #{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "MT16 ins teacher #{k}")
  t.pseudonyms.create!(unique_id: "mt16i#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_teacher(t, enrollment_state: "active")
  topic = c.discussion_topics.create!(title: "Insight me", message: "<p>Go</p>", user: t)
  insight = topic.insights.create!(user: t, workflow_state: "completed")
  (1..5).each do |i|
    s = User.create!(name: "MT16 ins student #{k}#{i}")
    c.enroll_student(s, enrollment_state: "active")
    entry = topic.discussion_entries.create!(message: "This is a test entry #{i}", user: s)
    insight.entries.create!(discussion_topic: topic, discussion_entry: entry, discussion_entry_version: entry.discussion_entry_versions.first,
                            locale: "en", dynamic_content_hash: "hash",
                            ai_evaluation: { "relevance_classification" => "relevant", "confidence" => 3, "notes" => "notes" },
                            ai_evaluation_human_feedback_liked: false, ai_evaluation_human_feedback_disliked: false,
                            ai_evaluation_human_feedback_notes: "")
    out["student#{i}_#{k}"] = s.id
  end
  empty = c.discussion_topics.create!(title: "Nothing yet", message: "<p>Go</p>", user: t)
  empty.insights.create!(user: t, workflow_state: "failed")
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["course_#{k}"] = c.id
  out["topic_#{k}"] = topic.id
  out["empty_#{k}"] = empty.id
end
puts out.to_json
