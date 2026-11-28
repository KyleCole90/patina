# Seeds a course under a second root account with CSP on, viewed from the
# default domain, for http_diff_csp.py (slot 10). Prints one JSON line.
# Seeds a course, users, graded discussion topic with entry, and announcement
# for mobile_embed parity checks (slot 10).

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

now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default

def make_user(root, name)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root, workflow_state: "active")
  [u, p.id]
end

csp = Account.create!(name: "csp account")
csp.enable_feature!(:javascript_csp)
csp.enable_csp!
csp.add_domain!("example.org")
course = csp.courses.create!(name: "csp course", workflow_state: "available")
teacher, t_ps = make_user(root, "teacher")
student, s_ps = make_user(root, "student")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
page = course.wiki_pages.create!(title: "Page1", body: "<p>plain</p>", workflow_state: "active")
front = course.wiki_pages.create!(title: "Front", body: "<p>front</p>", workflow_state: "active")
front.set_as_front_page!
puts({ now: Time.utc(2026, 11, 23, 12).iso8601, course_id: course.id, page: page.url, teacher: t_ps, student: s_ps }.to_json)
