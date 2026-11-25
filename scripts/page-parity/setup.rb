# Runs under `rails runner` (test env) for page-parity. Empties the DB the
# way the spec harness does between examples, then builds a root account,
# a course, and one user per role, and prints their pseudonym ids as JSON.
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
course = Course.create!(account: root, name: "Parity 101", course_code: "P101", workflow_state: "available")

def user(name)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  u
end
student = user("student")
course.enroll_student(student, enrollment_state: "active")
teacher = user("teacher")
course.enroll_teacher(teacher, enrollment_state: "active")
admin = user("admin")
root.account_users.create!(user: admin)
nobody = user("nobody")
contrast = user("contrast")
contrast.enable_feature!(:high_contrast)
course.enroll_student(contrast, enrollment_state: "active")
teacher.communication_channels.create!(path: "teacher@example.com", path_type: "email").confirm!
Notification.create!(name: "Grading Stuff", category: "Grading")
# course and account navigation: more roles, a custom tab order with
# hidden tabs, and LTI tabs from the course and the account
ta = user("ta")
course.enroll_ta(ta, enrollment_state: "active")
designer = user("designer")
course.enroll_designer(designer, enrollment_state: "active")
keymgr = user("keymgr")
key_role = Role.create!(name: "Key Manager", base_role_type: "AccountMembership", account: root)
root.role_overrides.create!(permission: "manage_developer_keys", enabled: true, role: key_role)
root.role_overrides.create!(permission: "read_course_list", enabled: true, role: key_role)
root.account_users.create!(user: keymgr, role: key_role)
tool = ->(context, name, placements) do
  context.context_external_tools.create!(name:, url: "http://tool.example.com/launch",
                                         consumer_key: "key", shared_secret: "secret", **placements)
end
course_tool = tool.(course, "Course Tool", course_navigation: { text: "Course Tool" })
tool.(course, "Off Tool", course_navigation: { text: "Off Tool", default: "disabled" })
tool.(course, "Blank Tool", course_navigation: { text: "Blank Tool", windowTarget: "_blank" })
tool.(root, "Admin Tool", course_navigation: { text: "Admin Tool", visibility: "admins" },
                           account_navigation: { text: "Account Tool" })
course.update!(tab_configuration: [
  { id: Course::TAB_HOME }, { id: Course::TAB_MODULES }, { id: course_tool.asset_string },
  { id: Course::TAB_ASSIGNMENTS }, { id: Course::TAB_PAGES, hidden: true },
  { id: Course::TAB_FILES, hidden: true }, { id: Course::TAB_PEOPLE }
])
course.wiki_pages.create!(title: "A page", body: "hi")
course.assignments.create!(title: "An assignment")
root.enable_feature!(:a11y_checker_ga1)
# blueprint master and child courses (load_blueprint_courses_ui), with a
# sub-account and a term for the master's sync UI
root.sub_accounts.create!(name: "Parity Sub")
root.enrollment_terms.create!(name: "Parity Term")
master = Course.create!(account: root, name: "Parity Master", course_code: "PM", workflow_state: "available")
child = Course.create!(account: root, name: "Parity Child", course_code: "PC", workflow_state: "available")
[master, child].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
end
MasterCourses::MasterTemplate.set_as_master_course(master).add_child_course!(child)
# Rails saves these on a user's first page view; do it here so both
# servers see the same rows
User.where.not(id: nil).find_each { |u| u.update!(features_used: "cc_prefs") }

puts JSON.generate(
  course: course.id,
  account: root.id,
  master: master.id,
  child: child.id,
  student: student.pseudonym.id,
  teacher: teacher.pseudonym.id,
  admin: admin.pseudonym.id,
  nobody: nobody.pseudonym.id,
  contrast: contrast.pseudonym.id,
  ta: ta.pseudonym.id,
  designer: designer.pseudonym.id,
  keymgr: keymgr.pseudonym.id
)
