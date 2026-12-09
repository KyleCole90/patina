# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for accounts-shell Gate 1.
# Prints one JSON line with ids.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name, tz = nil)
  u = User.create!(name:, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p.id]
end

out = { root: root.id }
admin, out[:admin_p] = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, out[:teacher_p] = make_user(root, "Teacher One", "America/Denver")
student, out[:student_p] = make_user(root, "Student One")
observer, out[:observer_p] = make_user(root, "Observer One")
linked, out[:linked_p] = make_user(root, "Linked Observer")
outsider, out[:outsider_p] = make_user(root, "Outsider One")

sub = root.sub_accounts.create!(name: "Sub One")
out[:sub] = sub.id
c = sub.courses.create!(name: "Some Course", workflow_state: "available")
out[:course] = c.id
c.enroll_teacher(teacher, enrollment_state: "active")
c.enroll_student(student, enrollment_state: "active")
oe = c.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
oe.update!(associated_user_id: student.id)
c2 = root.courses.create!(name: "Other Course", workflow_state: "available")
out[:course2] = c2.id
c2.enroll_student(teacher, enrollment_state: "active")
gone = root.courses.create!(name: "Gone Course", workflow_state: "available")
gone.destroy
out[:gone] = gone.id
g = c.groups.create!(name: "Group One")
g.add_user(student)
g.add_user(teacher)
out[:group] = g.id

# a UserObservationLink with no observer enrollment: the profile's Observing tab
UserObservationLink.create_or_restore(observer: linked, student:, root_account: root)

# global_navigation tools, one requiring permissions (external_tools_spec)
admin_tool = root.context_external_tools.new(name: "a", domain: "google.com", consumer_key: "12345", shared_secret: "secret")
admin_tool.global_navigation = { visibility: "admins", url: "http://www.example.com", text: "Example URL" }
admin_tool.save!
member_tool = root.context_external_tools.new(name: "b", domain: "google.com", consumer_key: "12345", shared_secret: "secret")
member_tool.global_navigation = { url: "http://www.example.com", text: "Example URL 2" }
member_tool.save!
perm_tool = root.context_external_tools.new(name: "c", domain: "google.com", consumer_key: "12345", shared_secret: "secret")
perm_tool.global_navigation = { required_permissions: "manage_assignments_add,manage_calendar", url: "http://www.example.com", text: "Example URL 3" }
perm_tool.save!

# course reports: the teacher's, another user's, a deleted one
r1 = CourseReport.create!(course: c, user: teacher, root_account: root, report_type: "course_pace_docx",
                          parameters: ActiveSupport::HashWithIndifferentAccess.new(enrollment_ids: ["1"]))
out[:report_progress] = Progress.create!(context: r1, tag: "course_report", completion: 42.7).id
out[:report] = r1.id
r2 = CourseReport.create!(course: c, user: admin, root_account: root, report_type: "course_pace_docx", workflow_state: "complete",
                          parameters: {})
out[:report2] = r2.id
r3 = CourseReport.create!(course: c, user: teacher, root_account: root, report_type: "course_pace_docx", workflow_state: "deleted")
out[:report3] = r3.id
# progresses whose context row is gone (Rails: nil.grants_any_right?)
out[:orphans] = %w[EpubExport SisBatch ContentMigration CourseReport Assignment].map do |t|
  pr = Progress.create!(context: r1, tag: "orphan")
  pr.update_columns(context_type: t, context_id: 0)
  pr.id
end
puts out.to_json
