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


# --- seed_fb: the feedback link on, a custom help link name ---
Setting.set("show_feedback_link", "true")
root = Account.find(out[:root])
root.settings[:help_link_name] = %(Ask "us")
root.save!

# an email channel whose path EmailAddressValidator rejects, and an SMS one
bad = User.create!(name: "Bad Address")
bad_cc = bad.communication_channels.create!(path: "bad@example.com")
bad_cc.update_columns(path: "bad address@example.com", confirmation_code: "badaddresscode")
out[:bad_cc_code] = "badaddresscode"
sms = User.create!(name: "Sms Only")
sms_cc = sms.communication_channels.create!(path: "5551234567@txt.example.com", path_type: "sms")
sms_cc.update_columns(confirmation_code: "smsonlycode")

# registered users with an unconfirmed second address: one with a login
# whose unique_id needs escaping, one without a login
reg, out[:reg_p] = make_user(root, "Reg User", login: "reg+x@example.com")
reg.communication_channels.create!(path: "reg2@example.com", workflow_state: "unconfirmed").update_columns(confirmation_code: "regunconfirmed")
nolog = User.create!(name: "No Login", workflow_state: "registered")
nolog.communication_channels.create!(path: "nolog@example.com", workflow_state: "unconfirmed").update_columns(confirmation_code: "nologinunconfirmed")

puts out.to_json
