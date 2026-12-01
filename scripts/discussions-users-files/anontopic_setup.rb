# frozen_string_literal: true
# Gate 1 fixture: a public course with topics of each kind, a private course, and a login.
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
root = Account.default
t = User.create!(name: "teacher", workflow_state: "registered")
t.pseudonyms.create!(unique_id: "anon_t@example.com", password: "asdfasdf", password_confirmation: "asdfasdf", account: root)
pub = Course.create!(name: "Public", account: root, workflow_state: "available", is_public: true)
priv = Course.create!(name: "Private", account: root, workflow_state: "available")
[pub, priv].each { |c| c.enroll_teacher(t, enrollment_state: "active") }
graded = pub.discussion_topics.create!(title: "Graded", assignment: pub.assignments.create!(name: "a"))
plain = pub.discussion_topics.create!(title: "Plain")
ann = pub.announcements.create!(title: "Ann", message: "m")
gc = pub.group_categories.create!(name: "gc")
gc.groups.create!(name: "g1", context: pub)
group = pub.discussion_topics.create!(title: "Group", group_category: gc)
deleted = pub.discussion_topics.create!(title: "Deleted")
deleted.destroy
pt = priv.discussion_topics.create!(title: "Priv")
puts({ pub: pub.id, priv: priv.id, graded: graded.id, plain: plain.id, ann: ann.id, group: group.id, deleted: deleted.id, priv_topic: pt.id }.to_json)
