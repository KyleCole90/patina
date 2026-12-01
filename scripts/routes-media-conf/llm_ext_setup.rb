# frozen_string_literal: true
# Fixture for LLM summary: existing summary reuse, Cedar ON, and Bedrock creds (w16 routes-media-conf).
require "json"
tag = SecureRandom.hex(4)
Account.default.enable_feature!(:discussion_summary)
if ENV["CEDAR"] == "1"
  Account.default.enable_feature!(:discussion_summary_with_cedar)
else
  Account.default.disable_feature!(:discussion_summary_with_cedar)
end
out = {}
%w[a b].each do |k|
  c = Course.create!(name: "RMC llm #{k}", account: Account.default)
  c.offer!
  t = User.create!(name: "RMC llm teacher #{k}")
  t.pseudonyms.create!(unique_id: "rmcllmt#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_teacher(t, enrollment_state: "active")
  s = User.create!(name: "RMC llm student #{k}")
  s.pseudonyms.create!(unique_id: "rmcllms#{k}_#{tag}@example.com", account: Account.default)
  c.enroll_student(s, enrollment_state: "active")

  # Topic 1: fresh (no summaries yet)
  fresh = c.discussion_topics.create!(title: "Fresh LLM Topic", message: "<p>Discuss &amp; share</p>", user: t)
  fresh.reply_from(user: s, text: "<p>Great discussion post!</p>")

  # Topic 2: has matching raw + refined summaries already stored!
  cached = c.discussion_topics.create!(title: "Cached LLM Topic", message: "<p>Cached prompt</p>", user: t)
  cached.reply_from(user: s, text: "<p>Cached student reply</p>")
  raw_cfg = LLMConfigs.config_for("discussion_topic_summary_raw")
  ref_cfg = LLMConfigs.config_for("discussion_topic_summary_refined")
  focus = DiscussionTopic::PromptPresenter.focus_for_summary(user_input: nil)
  raw_content = { CONTENT: DiscussionTopic::PromptPresenter.new(cached).content_for_summary, FOCUS: focus }
  raw_hash = Digest::SHA256.hexdigest(raw_content.to_json)
  raw_sum = cached.summaries.create!(
    llm_config_version: raw_cfg.name, dynamic_content_hash: raw_hash, user: t,
    summary: "Precomputed raw summary", input_tokens: 10, output_tokens: 5, generation_time: 0.1
  )
  pretty = Object.new.extend(LocaleSelection).available_locales["en"]
  ref_content = {
    CONTENT: DiscussionTopic::PromptPresenter.raw_summary_for_refinement(raw_summary: raw_sum.summary),
    FOCUS: focus, LOCALE: pretty
  }
  ref_hash = Digest::SHA256.hexdigest(ref_content.to_json)
  ref_sum = cached.summaries.create!(
    llm_config_version: ref_cfg.name, dynamic_content_hash: ref_hash, user: t,
    summary: "Precomputed refined summary", input_tokens: 12, output_tokens: 6, generation_time: 0.1,
    parent: raw_sum, locale: "en"
  )

  out["course_#{k}"] = c.id
  out["teacher_#{k}_p"] = t.pseudonyms.first.id
  out["teacher_uuid_#{k}"] = t.uuid
  out["fresh_#{k}"] = fresh.id
  out["cached_#{k}"] = cached.id
  out["ref_sum_#{k}"] = ref_sum.id
end
puts out.to_json
