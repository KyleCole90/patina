# frozen_string_literal: true
# Seeds master + child blueprint courses with locked/unlocked wiki pages
# for Gate 1 parity checks (slot 10).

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
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  [u, p.id]
end

master = Course.create!(name: "MasterCourse", account: root, workflow_state: "available")
child = Course.create!(name: "ChildCourse", account: root, workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
outsider, o_ps = make_user(root, "outsider")
[master, child].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
end

tpl = MasterCourses::MasterTemplate.set_as_master_course(master)
tpl.update!(default_restrictions: { content: true, points: true })
tpl.add_child_course!(child)

m_unlocked = m_locked = c_unlocked = c_locked = c_local = nil
Timecop.freeze(now) do
  m_unlocked = master.wiki_pages.create!(title: "MasterUnlocked", body: "<p>hello</p>")
  m_locked = master.wiki_pages.create!(title: "MasterLocked", body: "<p>locked</p>")
  t_un = tpl.create_content_tag_for!(m_unlocked)
  t_lo = tpl.create_content_tag_for!(m_locked)
  t_lo.update!(restrictions: { content: true })

  c_unlocked = child.wiki_pages.new(title: "ChildUnlocked", body: "<p>hello</p>")
  c_unlocked.migration_id = t_un.migration_id
  c_unlocked.save!

  c_locked = child.wiki_pages.new(title: "ChildLocked", body: "<p>locked</p>")
  c_locked.migration_id = t_lo.migration_id
  c_locked.save!

  c_local = child.wiki_pages.create!(title: "ChildLocal", body: "<p>local</p>")
end

puts JSON.generate(
  now: now.iso8601,
  master_id: master.id,
  child_id: child.id,
  m_unlocked: m_unlocked.url,
  m_locked: m_locked.url,
  c_unlocked: c_unlocked.url,
  c_locked: c_locked.url,
  c_local: c_local.url,
  teacher: t_ps,
  student: s_ps,
  outsider: o_ps
)
