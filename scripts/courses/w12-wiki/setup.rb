# frozen_string_literal: true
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
root.default_enrollment_term
root.allow_self_enrollment!

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  u.communication_channels.create!(path: "#{name.downcase.gsub(/\s+/, '_')}@example.com", path_type: "email", workflow_state: "active")
  root.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

teacher = mk_user(root, "Teacher")
student = mk_user(root, "Student")
courses = %w[links file iframe].map do |kind|
  c = root.courses.create!(name: "Wiki #{kind}", workflow_state: "available")
  c.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
  c.enroll_student(User.find(student[:id]), enrollment_state: "active")
  body = case kind
         when "links" then %(<p>See <a href="/courses/#{c.id}/pages/other">other</a> and <a href="/courses/#{c.id}/assignments">work</a>.</p>)
         when "file"
           att = c.attachments.create!(uploaded_data: StringIO.new("hello"), filename: "notes.txt", display_name: "notes.txt")
           %(<p><a class="instructure_file_link" href="/courses/#{c.id}/files/#{att.id}/download?wrap=1">notes</a></p>)
         else %(<p><iframe src="https://www.example.com/embed" width="300" height="200"></iframe></p>)
         end
  page = c.wiki_pages.create!(title: "Front", body:, workflow_state: "active", user: User.find(teacher[:id]))
  c.wiki.set_front_page_url!(page.url)
  c.reload.update!(default_view: "wiki")
  c.id
end
puts({ courses:, users: { teacher:, student: } }.to_json)
