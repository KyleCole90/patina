# frozen_string_literal: true
# Seeds a course whose discussion topics each carry an attachment, one pair
# (rails, rust) per case, for http_diff_topic_att.py (slot 10). Prints JSON.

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
  tok = u.access_tokens.create!(purpose: "topic_att_diff", developer_key: DeveloperKey.default)
  [u, tok.full_token]
end

course = Course.create!(name: "Att", account: root, workflow_state: "available")
teacher, t_tok = make_user(root, "teacher")
student, s_tok = make_user(root, "student")
_outsider, x_tok = make_user(root, "outsider")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")

cases = %w[title message podcast type unpublish lock student outsider anon destroy destroy_locked]
pairs = {}
Timecop.freeze(now) do
  cases.each do |c|
    pairs[c] = %w[rails rust].map do |side|
      att = course.attachments.create!(uploaded_data: StringIO.new("hello #{c}"), filename: "f.txt", display_name: "f.txt")
      t = course.discussion_topics.create!(title: "T #{c}", message: "<p>m</p>", user: teacher,
                                           podcast_enabled: true, attachment: att,
                                           lock_at: (c == "destroy_locked" ? now - 1.day : nil))
      [side, { topic: t.id, att: att.id, uuid: att.uuid }]
    end.to_h
  end
end

puts JSON.generate(now: now.iso8601, course_id: course.id, teacher: t_tok, student: s_tok,
                   outsider: x_tok, pairs:)
