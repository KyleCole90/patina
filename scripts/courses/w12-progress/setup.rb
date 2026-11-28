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
pairs = %w[fresh partial done].to_h do |label|
  ids = [0, 1].map do |i|
    c = root.courses.create!(name: "Prog #{label} #{i}", workflow_state: "available")
    c.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
    s = mk_user(root, "S #{label} #{i}")
    c.enroll_student(User.find(s[:id]), enrollment_state: "active")
    m1 = c.context_modules.create!(name: "One")
    a = c.assignments.create!(title: "A", submission_types: "online_text_entry", points_possible: 5)
    t1 = m1.add_item(type: "assignment", id: a.id)
    m1.completion_requirements = { t1.id => { type: "must_submit" } }; m1.save!
    m2 = c.context_modules.create!(name: "Two", prerequisites: [{ id: m1.id, type: "context_module", name: "One" }])
    pg = c.wiki_pages.create!(title: "P", body: "x")
    t2 = m2.add_item(type: "wiki_page", id: pg.id)
    m2.completion_requirements = { t2.id => { type: "must_view" } }; m2.save!
    student = User.find(s[:id])
    m1.evaluate_for(student) if label == "partial"
    a.submit_homework(student, body: "done") if label == "done"
    { id: c.id, student: s }
  end
  [label, ids]
end
puts({ users: { teacher: }, pairs: }.to_json)
