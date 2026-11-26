# frozen_string_literal: true
# Seeds slot DB for cp9-fix-b item 4 (course files page asset_user_accesses).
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

t1 = mk_user(root, "Teacher One")
t2 = mk_user(root, "Teacher Two")
s1 = mk_user(root, "Student One")
s2 = mk_user(root, "Student Two")
outsider = mk_user(root, "Outsider Files")

c = Course.create!(name: "Files Access Course", account: root, root_account: root, workflow_state: "available")
c.enroll_teacher(User.find(t1[:id]), enrollment_state: "active")
c.enroll_teacher(User.find(t2[:id]), enrollment_state: "active")
c.enroll_student(User.find(s1[:id]), enrollment_state: "active")
c.enroll_student(User.find(s2[:id]), enrollment_state: "active")
Attachment.create!(context: c, filename: "syllabus.txt", display_name: "syllabus.txt", uploaded_data: StringIO.new("hello"))

puts({
  users: { t1:, t2:, s1:, s2:, outsider: },
  course: c.id,
}.to_json)
