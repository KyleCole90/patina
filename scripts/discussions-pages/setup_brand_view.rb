# frozen_string_literal: true
# Seeds a topic with a built materialized view, a newer entry and a root
# account brand config with mobile overrides, for http_diff_brand_view.py (slot 10).

require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)
RequestCache.clear

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  tok = u.access_tokens.create!(purpose: "brand_view_diff", developer_key: DeveloperKey.default)
  [u, tok.full_token]
end

course = Course.create!(name: "B", account: root, workflow_state: "available")
teacher, t_tok = make_user(root, "teacher")
student, s_tok = make_user(root, "student")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
topic = course.discussion_topics.create!(title: "title", message: "message", user: teacher, discussion_type: "threaded")
root1 = topic.reply_from(user: student, html: "root1")
root1.reply_from(user: teacher, html: "<p>reply <b>one</b></p>")
mv = DiscussionTopic::MaterializedView.for(topic)
# `update_materialized_view` without its replication wait or job
mv.generation_started_at = Time.zone.now
mv.json_structure, mv.participants_array, mv.entry_ids_array = mv.build_materialized_view(use_master: true)
mv.save!
DiscussionEntry.update_all(updated_at: 5.minutes.ago)
root1.reply_from(user: teacher, html: "reply2")
bc = BrandConfig.create!(mobile_css_overrides: "https://example.com/m.css", mobile_js_overrides: "https://example.com/m.js")
root.brand_config_md5 = bc.md5
root.save!
puts({ now: Time.now.utc.iso8601, course_id: course.id, topic_id: topic.id, teacher: t_tok, student: s_tok }.to_json)
