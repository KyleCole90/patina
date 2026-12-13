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


# seed_au: the admin notifications, a sub-account admin who gets them, and
# users to add (pre-registered with and without a login, and registered)
{ "New Account User" => "Other", "Account User Registration" => "Registration",
  "Account User Notification" => "Registration" }.each do |n, cat|
  Notification.create!(name: n, category: cat, delay_for: 0)
end
sub = Account.find(out[:sub])
subadmin, out[:subadmin_p] = make_user(root, "Sub <Admin> & Co", login: "subadmin@example.com")
sub.account_users.create!(user: subadmin)
sub.update!(name: "Sub \"One\" <b>")
newbie = User.create!(name: "New <Bie>", sortable_name: "Bie, New")
newbie.communication_channels.create!(path: "bie@example.com", path_type: "email")
newbie.pseudonyms.create!(account: root, unique_id: "bielogin")
out[:newbie_id] = newbie.id
nologin = User.create!(name: "No Login")
nologin.communication_channels.create!(path: "nologin@example.com", path_type: "email")
out[:nologin_id] = nologin.id
imm, = make_user(root, "Imm Ediate")
sub.account_users.create!(user: imm)
NotificationPolicy.find_or_initialize_by(notification: Notification.find_by(name: "New Account User"),
                                         communication_channel: imm.communication_channels.first)
                  .update!(frequency: "immediately")
same = User.create!(name: "Same Login")
same.communication_channels.create!(path: "same@example.com", path_type: "email")
same.pseudonyms.create!(account: root, unique_id: "same@example.com")
out[:same_id] = same.id
old, = make_user(root, "Old Admin")
sub.account_users.create!(user: old).destroy
out[:old_id] = old.id
out[:subadmin_id] = subadmin.id
reg, = make_user(root, "Reg Ular")
out[:reg_id] = reg.id
puts out.to_json

if ENV["APPEARANCE"] == "admins"
  other = Account.create!(name: "Other root")
  visitor, = make_user(other, "Visitor One")
  out[:visitor] = visitor.id
  out[:invalid_role] = other.roles.create!(name: "Foreign admin", base_role_type: "AccountMembership").id
  out[:course_role] = root.roles.create!(name: "Instructor", base_role_type: "TeacherEnrollment").id
  admin.pseudonyms.create!(account: sa, unique_id: "sa.admin@example.com", password: "password123", password_confirmation: "password123")
  puts out.to_json
end
