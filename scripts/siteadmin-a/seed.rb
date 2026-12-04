# frozen_string_literal: true

# Gate 1 seed for siteadmin-a: a course world with no Site Admin account
# and no site_admin_account_id setting. Prints one JSON line of ids.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!

root = Account.default(force_create: true)
def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end
teacher, teacher_p = make_user(root, "Teacher One")
student, student_p = make_user(root, "Student One")
_outsider, outsider_p = make_user(root, "Out Sider")
course = Course.create!(name: "Course", account: root, workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
asg = course.assignments.create!(title: "A1", points_possible: 10, due_at: 2.days.from_now, workflow_state: "published")
topic = course.discussion_topics.create!(title: "T1", message: "hi", user: teacher, workflow_state: "active")
page = course.wiki_pages.create!(title: "P1", body: "body")

# whatever the setup touched, no Site Admin remains
sa_id = Setting.get("site_admin_account_id", nil)
Setting.where(name: "site_admin_account_id").delete_all
if sa_id
  Role.where(root_account_id: sa_id).delete_all
  EnrollmentTerm.where(root_account_id: sa_id).delete_all
  AuthenticationProvider.where(account_id: sa_id).delete_all
  FeatureFlag.where(context_type: "Account", context_id: sa_id).delete_all
  TermsOfService.where(account_id: sa_id).delete_all
  Account.where(id: sa_id).delete_all
end
raise "site admin left" if Account.where(name: "Site Admin").exists?

puts({ root: root.id, course: course.id, asg: asg.id, topic: topic.id, page: page.url,
       teacher_p: teacher_p.id, student_p: student_p.id, outsider_p: outsider_p.id }.to_json)
