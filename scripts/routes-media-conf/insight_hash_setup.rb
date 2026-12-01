# frozen_string_literal: true
# Fixture for insight with real 64-hex SHA-256 dynamic_content_hash (w16 routes-media-conf).
require "json"
tag = SecureRandom.hex(4)
Account.default.enable_feature!(:discussion_insights)
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "RMC ins #{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "RMC ins teacher #{k}")
  t.pseudonyms.create!(unique_id: "rmcinst#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_teacher(t, enrollment_state: "active")

  students = (1..3).map do |i|
    s = User.create!(name: "RMC ins student #{k}#{i}")
    s.pseudonyms.create!(unique_id: "rmcinss#{k}#{i}_#{tag}@example.com", account: Account.default)
    c.enroll_student(s, enrollment_state: "active")
    s
  end

  # Topic 1: s1 matches stored SHA-256 hash, s2 has stale 64-hex hash, s3 has attachment & matching hash
  topic = c.discussion_topics.create!(title: "Ins & <Topic> #{k}", message: "<p>Prompt &amp; details</p>", user: t)
  e1 = topic.reply_from(user: students[0], text: "<p>Hello world from student 1</p>")
  e2 = topic.reply_from(user: students[1], text: "<p>Edited post from student 2</p>")
  att = Attachment.create!(context: c, filename: "notes.pdf", display_name: "notes.pdf", content_type: "application/pdf", uploaded_data: StringIO.new("%PDF"))
  att.update_column(:word_count, 42)
  e3 = topic.reply_from(user: students[2], text: "<p>See attached file</p>", attachment: att)

  ins = topic.insights.create!(user: t, workflow_state: "completed", root_account: Account.default)
  pp = DiscussionTopic::PromptPresenter.new(topic)
  pretty = Object.new.extend(LocaleSelection).available_locales["en"]
  h1 = DiscussionTopicInsight::Entry.hash_for_dynamic_content(content: pp.content_for_insight(entries: [e1]), pretty_locale: pretty)
  h3 = DiscussionTopicInsight::Entry.hash_for_dynamic_content(content: pp.content_for_insight(entries: [e3]), pretty_locale: pretty)

  ins.entries.create!(discussion_topic: topic, discussion_entry: e1, discussion_entry_version: e1.discussion_entry_versions.first, locale: "en", dynamic_content_hash: h1, ai_evaluation: { final_label: "relevant", feedback: "good" })
  ins.entries.create!(discussion_topic: topic, discussion_entry: e2, discussion_entry_version: e2.discussion_entry_versions.first, locale: "en", dynamic_content_hash: "a" * 64, ai_evaluation: { final_label: "relevant", feedback: "old" })
  ins.entries.create!(discussion_topic: topic, discussion_entry: e3, discussion_entry_version: e3.discussion_entry_versions.first, locale: "en", dynamic_content_hash: h3, ai_evaluation: { final_label: "relevant", feedback: "att" })

  # Topic 2: all students matched -> needs_processing = false
  topic_done = c.discussion_topics.create!(title: "Done Topic #{k}", message: "All processed", user: t)
  ed1 = topic_done.reply_from(user: students[0], text: "Done post")
  ins_done = topic_done.insights.create!(user: t, workflow_state: "completed", root_account: Account.default)
  pp2 = DiscussionTopic::PromptPresenter.new(topic_done)
  hd1 = DiscussionTopicInsight::Entry.hash_for_dynamic_content(content: pp2.content_for_insight(entries: [ed1]), pretty_locale: pretty)
  ins_done.entries.create!(discussion_topic: topic_done, discussion_entry: ed1, discussion_entry_version: ed1.discussion_entry_versions.first, locale: "en", dynamic_content_hash: hd1, ai_evaluation: { final_label: "relevant", feedback: "ok" })

  out["course_#{k}"] = c.id
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["topic_#{k}"] = topic.id
  out["done_#{k}"] = topic_done.id
  students.each_with_index { |s, i| out["s#{i + 1}_#{k}"] = s.id }
end
puts out.to_json
