# Runs under `rails runner` (test env) for page-env Gate 1 parity.
# Empties the DB, builds courses with LTI tools, conditional release,
# sections, mark-as-done module items, sub-account inherited settings,
# and viewers (teacher, student, admin, observer, ta, anonymous on public course),
# and prints their ids as JSON.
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

root = Account.default

def mk_user(name)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  u
end

teacher = mk_user("teacher")
student = mk_user("student")
admin = mk_user("admin")
root.account_users.create!(user: admin)
observer = mk_user("observer")
ta = mk_user("ta")

# Course 1: standard course with LTI RCE + wiki menu tools, 2 sections,
# front page (2 revisions), draft page, student-editable page, and mark-as-done module item.
c1 = Course.create!(account: root, name: "Pages 101", course_code: "PG101", workflow_state: "available")
c1.course_sections.create!(
  name: "Section B",
  start_at: Time.utc(2026, 2, 1),
  end_at: Time.utc(2026, 5, 1),
  restrict_enrollments_to_section_dates: true
)
c1.enroll_teacher(teacher, enrollment_state: "active")
c1.enroll_student(student, enrollment_state: "active")
c1.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
c1.enroll_ta(ta, enrollment_state: "active")

c1.context_external_tools.create!(
  name: "Wiki RCE Tool",
  url: "http://tool.example.com/launch",
  consumer_key: "key",
  shared_secret: "secret",
  editor_button: {
    text: "RCE Tool",
    icon_url: "http://tool.example.com/icon.png",
    selection_width: 640,
    selection_height: 480,
    use_tray: true
  },
  wiki_page_menu: {
    text: "Page Action",
    icon_url: "http://tool.example.com/page.png"
  },
  wiki_index_menu: {
    text: "Admin Index Action",
    visibility: "admins"
  }
)
c1.context_external_tools.create!(
  name: "Members Tool",
  url: "http://tool.example.com/members",
  consumer_key: "key",
  shared_secret: "secret",
  editor_button: {
    text: "Members RCE",
    visibility: "members"
  },
  wiki_page_menu: {
    text: "Members Page Menu",
    visibility: "members"
  }
)

front = c1.wiki_pages.create!(title: "Front Welcome", body: "<p>Welcome to the course</p>", workflow_state: "active", user: teacher)
front.update!(body: "<p>Welcome to the course v2</p>", user: teacher)
c1.wiki.update!(front_page_url: front.url, has_no_front_page: false)

draft = c1.wiki_pages.create!(title: "Draft Notes", body: "Teacher draft only", workflow_state: "unpublished", user: teacher)
collab = c1.wiki_pages.create!(title: "Student Collab", body: "<p>Editable by students</p>", workflow_state: "active", editing_roles: "teachers,students", user: teacher)

# Add a module with must_mark_done requirement for collab page
mod = c1.context_modules.create!(name: "Week 1", workflow_state: "active")
tag = mod.add_item(type: "wiki_page", id: collab.id)
mod.completion_requirements = [{ id: tag.id, type: "must_mark_done" }]
mod.save!

# Course 2: conditional release enabled, course dates restricted, default_wiki_editing_roles,
# public course (reachable by anonymous), hidden files tab.
# Also test root account inherited settings (disable_rce_media_uploads, allow_assign_to_differentiation_tags).
root.settings[:disable_rce_media_uploads] = { value: true, locked: false }
root.settings[:allow_assign_to_differentiation_tags] = { value: true, locked: false }
root.save!

c2 = Course.create!(
  account: root,
  name: "Mastery 202",
  course_code: "M202",
  workflow_state: "available",
  is_public: true,
  conditional_release: true,
  default_wiki_editing_roles: "teachers,students",
  restrict_enrollments_to_course_dates: true,
  start_at: Time.utc(2026, 1, 15),
  conclude_at: Time.utc(2026, 6, 15)
)
c2.update!(
  tab_configuration: [
    { id: Course::TAB_HOME },
    { id: Course::TAB_PAGES },
    { id: Course::TAB_FILES, hidden: true }
  ]
)
c2.enroll_teacher(teacher, enrollment_state: "active")
c2.enroll_student(student, enrollment_state: "active")
c2.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
c2_page = c2.wiki_pages.create!(title: "Mastery Guide", body: "<p>Mastery paths page</p>", workflow_state: "active", user: teacher)
c2.wiki.update!(front_page_url: c2_page.url, has_no_front_page: false)

# Course 3: no front page set (tests 302 redirect on /wiki)
c3 = Course.create!(account: root, name: "No Front 303", course_code: "NF303", workflow_state: "available")
c3.enroll_teacher(teacher, enrollment_state: "active")
c3.wiki_pages.create!(title: "Regular Page", body: "Plain text", workflow_state: "active", user: teacher)

# Course 4: subaccount course (tests page/shell.rs subaccount handling)
sub = root.sub_accounts.create!(name: "Engineering Subaccount")
sub_teacher = mk_user.call("sub_teacher", nil)
c4 = Course.create!(account: sub, name: "Subaccount 404", course_code: "S404", workflow_state: "available")
c4.enroll_teacher(sub_teacher, enrollment_state: "active")
c4_page = c4.wiki_pages.create!(title: "Sub Page", body: "<p>Hello subaccount</p>", workflow_state: "active", user: sub_teacher)

User.where.not(id: nil).find_each { |u| u.update!(features_used: "cc_prefs") }

puts JSON.generate(
  c1: c1.id,
  c1_front: front.url,
  c1_front_id: front.id,
  c1_draft: draft.url,
  c1_collab: collab.url,
  c1_tag: tag.id,
  c2: c2.id,
  c2_page: c2_page.url,
  c3: c3.id,
  c4: c4.id,
  c4_page: c4_page.url,
  teacher: teacher.pseudonym.id,
  sub_teacher: sub_teacher.pseudonym.id,
  student: student.pseudonym.id,
  admin: admin.pseudonym.id,
  observer: observer.pseudonym.id,
  ta: ta.pseudonym.id
)
