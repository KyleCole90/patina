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

admin = mk_user(root, "Admin", admin: true)
pairs = [0, 1].map do |i|
  c = root.courses.create!(name: "Mods #{i}", workflow_state: "available", default_view: "modules")
  t = mk_user(root, "T #{i}")
  s = mk_user(root, "S #{i}")
  c.enroll_teacher(User.find(t[:id]), enrollment_state: "active")
  c.enroll_student(User.find(s[:id]), enrollment_state: "active")
  m1 = c.context_modules.create!(name: "First")
  a = c.assignments.create!(title: "A1", points_possible: 10, submission_types: "online_text_entry")
  tag = m1.add_item(type: "assignment", id: a.id)
  m1.completion_requirements = { tag.id => { type: "must_submit" } }
  m1.save!
  m2 = c.context_modules.create!(name: "Second", prerequisites: [{ id: m1.id, type: "context_module", name: m1.name }])
  pg = c.wiki_pages.create!(title: "P1", body: "hi")
  m2.add_item(type: "wiki_page", id: pg.id)
  m3 = c.context_modules.create!(name: "Third")
  # a stale progression the visit must re-evaluate
  m3.context_module_progressions.create!(user_id: s[:id], workflow_state: "locked")
  { id: c.id, teacher: t, student: s }
end
outsider = mk_user(root, "Outsider")
puts({ pairs:, outsider:, admin: }.to_json)
