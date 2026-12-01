# frozen_string_literal: true
# Gate 1 fixture for discussion_topics_api#duplicate of a checkpointed topic (the
# teacher v2 index spec's), twin sides a (Rails) and b (Rust).
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
root.enable_feature! :discussion_checkpoints
sides = %w[a b].to_h do |side|
  Timecop.freeze(now) do
    course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
    t = User.create!(name: "teacher#{side}", workflow_state: "registered")
    t.pseudonyms.create!(unique_id: "teacher#{side}@example.com", account: root)
    course.enroll_teacher(t, enrollment_state: "active")
    st = User.create!(name: "student#{side}", workflow_state: "registered")
    st.pseudonyms.create!(unique_id: "student#{side}@example.com", account: root)
    course.enroll_student(st, enrollment_state: "active")
    other = course.assignments.create!(title: "after", points_possible: 1)
    cp = DiscussionTopic.create_graded_topic!(course:, title: "checkpointed topic")
    cp.lock_at = 3.days.from_now
    cp.unlock_at = 3.days.ago
    cp.save!
    Checkpoints::DiscussionCheckpointCreatorService.call(
      discussion_topic: cp, checkpoint_label: CheckpointLabels::REPLY_TO_TOPIC,
      dates: [{ type: "everyone", due_at: 2.days.from_now },
              { type: "override", set_type: "ADHOC", student_ids: [st.id], due_at: 10.days.from_now }],
      points_possible: 6
    )
    Checkpoints::DiscussionCheckpointCreatorService.call(
      discussion_topic: cp, checkpoint_label: CheckpointLabels::REPLY_TO_ENTRY,
      dates: [{ type: "everyone", due_at: 3.days.from_now },
              { type: "override", set_type: "ADHOC", student_ids: [st.id], due_at: 10.days.from_now }],
      points_possible: 7, replies_required: 2
    )
    plain = DiscussionTopic.create_graded_topic!(course:, title: "plain graded")
    ungraded = course.discussion_topics.create!(title: "ungraded", user: t)
    [side, { course: course.id, cp: cp.id, plain: plain.id, ungraded: ungraded.id, other: other.id,
             teacher_p: t.pseudonyms.first.id, student_p: st.pseudonyms.first.id }]
  end
end
puts({ now: now.iso8601, sides: }.to_json)
