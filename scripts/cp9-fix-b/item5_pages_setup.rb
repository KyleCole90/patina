# frozen_string_literal: true
# Seeds slot DB for cp9-fix-b item 5 (missing wiki page edit html_url).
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

Account.site_admin
root = Account.default

def mk_user(root, name)
  u = User.create!(name:, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, "_")}@example.com")
  { id: u.id, pseudonym: p.id }
end

teacher = mk_user(root, "Teacher Pages")
student = mk_user(root, "Student Pages")
outsider = mk_user(root, "Outsider Pages")

c = Course.create!(name: "Pages Edit Course", account: root, root_account: root, workflow_state: "available")
c.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c.enroll_student(User.find(student[:id]), enrollment_state: "active")
existing = c.wiki_pages.create!(title: "Existing Page", body: "<p>hello</p>")

puts({
  users: { teacher:, student:, outsider: },
  course: c.id,
  existing_url: existing.url,
}.to_json)
