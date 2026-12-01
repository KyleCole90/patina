# frozen_string_literal: true
# Fixture for discussion summaries and insights (w16 media-tail): twins a (Rails) and b
# (Rust), each a course with discussion_summary on, a teacher, a student and a topic
# with replies. The LLM clients find no Bedrock credentials in the test environment.
require "json"
tag = SecureRandom.hex(4)
Account.default.enable_feature!(:discussion_summary)
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "MT16 llm #{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "MT16 llm teacher #{k}")
  t.pseudonyms.create!(unique_id: "mt16l#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_teacher(t, enrollment_state: "active")
  s = User.create!(name: "MT16 llm student #{k}")
  s.pseudonyms.create!(unique_id: "mt16ls#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(s, enrollment_state: "active")
  topic = c.discussion_topics.create!(title: "Summarize me", message: "<p>What do you think?</p>", user: t)
  topic.discussion_entries.create!(message: "I think it is fine.", user: s)
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["student_#{k}_p"] = s.pseudonyms.first.id
  out["teacher_#{k}"] = t.id
  out["teacher_uuid_#{k}"] = t.uuid
  out["course_#{k}"] = c.id
  out["topic_#{k}"] = topic.id
end
puts out.to_json
