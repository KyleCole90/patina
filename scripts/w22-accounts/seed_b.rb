# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for Wave 22 accounts Gate 1.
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
sa = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name, tz = nil, login: nil)
  u = User.create!(name:, sortable_name: name, workflow_state: "registered", time_zone: tz)
  p = u.pseudonyms.create!(account: root, unique_id: login || "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p.id]
end

out = { root: root.id, site_admin: sa.id }
admin, out[:admin_p] = make_user(root, "Admin One")
root.account_users.create!(user: admin)
sa.account_users.create!(user: admin)
teacher, out[:teacher_p] = make_user(root, "Teacher One")
student, out[:student_p] = make_user(root, "Alpha Student")
student2, out[:student2_p] = make_user(root, "Zeta Student")
observer, out[:observer_p] = make_user(root, "Observer One")
outsider, out[:outsider_p] = make_user(root, "Outsider One")
out[:student_id] = student.id
out[:student2_id] = student2.id
out[:observer_id] = observer.id

sub = root.sub_accounts.create!(name: "Sub One")
out[:sub] = sub.id
k5_sub = root.sub_accounts.create!(name: "K5 Sub")
K5::EnablementService.new(k5_sub).set_k5_settings(true, true)
k5_sub.save!
out[:k5_sub] = k5_sub.id

c = sub.courses.create!(name: "Some Course", workflow_state: "available")
out[:course] = c.id
c.enroll_teacher(teacher, enrollment_state: "active")
e_stu = c.enroll_student(student, enrollment_state: "active")
e_stu2 = c.enroll_student(student2, enrollment_state: "active")
oe1 = c.enroll_user(observer, "ObserverEnrollment", enrollment_state: "active")
oe1.update!(associated_user_id: student.id)
out[:active_enr_uuid] = e_stu.uuid
out[:teacher_enr_uuid] = c.teacher_enrollments.first.uuid
out[:student_uuid] = student.uuid
out[:teacher_uuid] = teacher.uuid

# users with the same sortable name, a short name, SIS ids
dup1, out[:dup1_p] = make_user(root, "Dup Same")
dup2, out[:dup2_p] = make_user(root, "Dup Same", login: "dup.two@example.com")
dup1.update!(short_name: "Shorty")
Pseudonym.find(out[:dup1_p]).update!(sis_user_id: "SIS-dup-1")
c.enroll_student(dup1, enrollment_state: "active")
c.enroll_student(dup2, enrollment_state: "active")
out[:dup1] = dup1.id

dt = c.discussion_topics.create!(title: "Topic One", message: "Hello\r\nthere & <b>bold</b>", user: teacher)
dt2 = c.discussion_topics.create!(title: "Ctl \u0001 Topic", message: "x &amp; y", user: teacher)
out[:topic] = dt.id
dt.discussion_entries.create!(message: "Reply & one", user: student)
c.announcements.create!(title: "Ann One", message: "News & stuff", user: teacher)

g = c.groups.create!(name: "Group One")
g.add_user(student)
g.add_user(teacher)
out[:group] = g.id
out[:gm_uuid] = g.group_memberships.where(user: student).first.uuid
g.discussion_topics.create!(title: "Group Topic", message: "gm\r\n& x", user: student)

nameless, out[:nameless_p] = make_user(root, "Nameless")
nameless.update_column(:name, nil)
c.enroll_teacher(nameless, enrollment_state: "active")
c.discussion_topics.create!(title: "By nameless", message: "m", user: nameless)


# --- seed_b: CSP tools, progresses, horizon ---
def tool(ctx, name, **attrs)
  t = ctx.context_external_tools.create!(name:, consumer_key: "k", shared_secret: "s", domain: "placeholder.test")
  t.update_columns(**attrs)
  t
end
root.enable_feature!(:javascript_csp)
root.enable_csp!
tool(sub, "T userinfo", domain: nil, url: "http://User:pw@Tool.Example.COM:8080/launch")
tool(sub, "T unicode domain", domain: "Exämple.ORG", url: nil)
tool(sub, "T protocol relative", domain: nil, url: "//proto.rel/x")
tool(sub, "T no host", domain: nil, url: "http:///nohost")
tool(sub, "T bad scheme", domain: nil, url: "1http://bad.test/")
tool(sub, "T empty domain", domain: "", url: "http://ignored.test/")
tool(sub, "T percent", domain: nil, url: "http://fo%6F.test./a")
tool(sub, "T port", domain: nil, url: "http://port.test:abc/")
tool(root, "T13 root", domain: "lti13.example.com", lti_version: "1.3")
tool(c, "Course tool", domain: nil, url: "https://Course.Tool.test/x")
tool(c, "Course 13", domain: "course13.test", lti_version: "1.3")
c.update!(account: sub)

# progresses
mig = ContentMigration.create!(context: c, user: admin, migration_type: "course_copy_importer")
mig.update_columns(context_id: 999_999)
out[:progress_mig] = Progress.create!(context: mig, tag: "t", user: admin).id
gc = c.group_categories.create!(name: "GC")
out[:progress_gc] = Progress.create!(context: gc, tag: "t", user: admin).id
Progress.where(id: out[:progress_gc]).update_all(context_type: "GroupCategory")
GroupCategory.where(id: gc.id).update_all(context_id: 999_999)
out[:progress_admin] = Progress.create!(context: root, tag: "t", user: admin).id
gmig = ContentMigration.create!(context: g, user: admin, migration_type: "zip_file_importer")
out[:progress_gmig] = Progress.create!(context: gmig, tag: "t", user: student).id

# horizon sub account
hz = root.sub_accounts.create!(name: "Horizon Sub")
root.enable_feature!(:horizon_course_setting)
hz.settings[:horizon_account] = { value: true }
hz.save!
out[:horizon_sub] = hz.id

puts out.to_json
