# frozen_string_literal: true
# Seeds the slot DB for the courses#settings gate 1 parity run.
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
root.manually_created_courses_account

def mk_user(root, name, admin: false)
  u = User.create!(name: name, short_name: name, sortable_name: name)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.gsub(/\s+/, '_')}@example.com")
  root.account_users.create!(user: u) if admin
  { id: u.id, pseudonym: p.id }
end

admin = mk_user(root, "Admin User", admin: true)
teacher = mk_user(root, "Teacher User")
ta = mk_user(root, "Limited TA")
student = mk_user(root, "Student User")
observer = mk_user(root, "Observer User")
outsider = mk_user(root, "Outsider User")

c1 = Course.create!(name: "Home <Modules>", course_code: "MOD101", account: root, root_account: root,
                    workflow_state: "available", default_view: "modules")
c1.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c1.enroll_student(User.find(student[:id]), enrollment_state: "active")
c1.enroll_ta(User.find(ta[:id]), enrollment_state: "active")
c1.enroll_user(User.find(observer[:id]), "ObserverEnrollment", enrollment_state: "active")
a1 = c1.assignments.create!(title: "Essay <1>", points_possible: 10, submission_types: "online_text_entry", workflow_state: "published")
pg = c1.wiki_pages.create!(title: "Reading Page", body: "hi")
m1 = c1.context_modules.create!(name: "Week 1")
t1 = m1.add_item(type: "assignment", id: a1.id)
t2 = m1.add_item(type: "wiki_page", id: pg.id)
m1.add_item(type: "context_module_sub_header", title: "Header & stuff")
m1.add_item(type: "external_url", url: "http://example.com", title: "Example")
m1.completion_requirements = { t1.id => { type: "must_submit" }, t2.id => { type: "must_view" } }
m1.save!
m2 = c1.context_modules.create!(name: "Week 2")
m2.prerequisites = "module_#{m1.id}"
m2.save!
m3 = c1.context_modules.create!(name: "Draft Module")
m3.workflow_state = "unpublished"
m3.save!
c1.context_modules.each { |m| m.evaluate_for(User.find(student[:id])) }

c2 = Course.create!(name: "Unpub Modules", account: root, root_account: root, default_view: "modules")
c2.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c2.context_modules.create!(name: "Only")

c3 = Course.create!(name: "No Progress", account: root, root_account: root, workflow_state: "available", default_view: "modules")
c3.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c3.enroll_student(User.find(student[:id]), enrollment_state: "active")
c3.context_modules.create!(name: "M")

# a course under another root account, reached from the default domain
other = Account.create!(name: "Other Root")
c4 = Course.create!(name: "Other Root Course", account: other, root_account: other, workflow_state: "available", default_view: "modules")
c4.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c4.enroll_student(User.find(student[:id]), enrollment_state: "active")
c4.context_modules.create!(name: "Elsewhere")
c5 = Course.create!(name: "Other Root Feed", account: other, root_account: other, workflow_state: "available", default_view: "feed")
c5.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c5.enroll_student(User.find(student[:id]), enrollment_state: "active")

# another root with CSP on: `csp_enabled?` reads the course's own root
csp_root = Account.create!(name: "CSP Root")
csp_root.enable_feature!(:javascript_csp)
csp_root.enable_csp!
csp_root.add_domain!("csp.example.com")
c6 = Course.create!(name: "CSP Root Course", account: csp_root, root_account: csp_root, workflow_state: "available", default_view: "modules")
c6.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")
c6.enroll_student(User.find(student[:id]), enrollment_state: "active")
c6.context_modules.create!(name: "Guarded")
c7 = Course.create!(name: "CSP Root Feed", account: csp_root, root_account: csp_root, workflow_state: "available", default_view: "feed")
c7.enroll_teacher(User.find(teacher[:id]), enrollment_state: "active")

puts({ users: { admin:, teacher:, ta:, student:, observer:, outsider: }, c1: c1.id, c2: c2.id, c3: c3.id, c4: c4.id, c5: c5.id, c6: c6.id, c7: c7.id }.to_json)
