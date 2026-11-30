# frozen_string_literal: true
# Seeds graded topics in pairs (Rails gets a, Rust gets b) for
# http_diff_graded_update.py (slot 10). Prints one JSON line.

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
def make_user(root, name, email)
  u = User.create!(name: name, workflow_state: "registered")
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  u.communication_channels.create!(path: email).confirm! if email
  [u, u.access_tokens.create!(purpose: "n", developer_key: DeveloperKey.default).full_token]
end
Notification.create!(name: "Updated Wiki Page", category: "TestImmediately")
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "C & #{side.upcase}", account: root, workflow_state: "available")
  teacher, tok = make_user(root, "teacher#{side}", "teacher#{side}@instructure.com")
  student, = make_user(root, "student#{side}", "student#{side}@instructure.com")
  quiet, = make_user(root, "quiet#{side}", nil)
  course.enroll_teacher(teacher, enrollment_state: "active")
  course.enroll_student(student, enrollment_state: "active")
  course.enroll_student(quiet, enrollment_state: "active")
  pages = {}
  { "front" => "front page", "hidden" => "hidden page", "rich" => "rich page", "fresh" => "fresh page", "draft" => "draft page" }.each do |k, t|
    pg = course.wiki_pages.create!(title: t, body: "<p>old</p>")
    pg.update!(workflow_state: "unpublished") if k == "draft"
    pg.update_attribute(:created_at, now - 1.hour) unless k == "fresh"
    pages[k] = pg.url
  end
  [side, { course: course.id, tok: tok, pages: pages }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
