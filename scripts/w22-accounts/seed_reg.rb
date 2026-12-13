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


# seed_reg: the registration notifications and creation_pending users to
# register (as communication_channels_spec builds them)
["Confirm Email Communication Channel", "Confirm Registration", "Pseudonym Registration",
 "Pseudonym Registration Done", "Merge Email Communication Channel"].each do |n|
  Notification.create!(name: n, category: "Registration", delay_for: 0)
end
def ccu(name, email)
  u = User.create!(name:) { |x| x.workflow_state = "creation_pending" }
  cc = u.communication_channels.create!(path: email) { |c| c.workflow_state = "unconfirmed" }
  [u, cc]
end
_, c1 = ccu("Reg One", "one@example.com")
out[:reg_c1] = c1.confirmation_code
_, c2 = ccu("Reg Two", "two@example.com")
out[:reg_c2] = c2.confirmation_code
_, c3 = ccu("Reg Three", "three@example.com")
out[:reg_c3] = c3.confirmation_code
# their addresses are taken as logins (no channel, so no merge
# candidates), so the form's `pseudonym[unique_id]` counts
%w[two three].each do |n|
  u = User.create!(name: "Taken #{n}", workflow_state: "registered")
  u.pseudonyms.create!(account: root, unique_id: "#{n}@example.com", password: "password123", password_confirmation: "password123")
end
if ENV["APPEARANCE"] == "registration"
  root.default_time_zone = "America/New_York"
  root.settings[:password_policy] = { minimum_character_length: "12", maximum_login_attempts: "11" }
  root.settings[:allow_additional_email_at_registration] = true
  root.save!
  c1.update_column(:confirmation_redirect, "https://www.example.com/after?q=hi%20there&x=1&x=2#info")
  c1.user.update_column(:preferences, { default_notifications_disabled: true, other_pref: "kept" })
end

if ENV["APPEARANCE"] == "reg_states"
  enrolled, ecc = ccu("Pending Enrollment", "invited@example.com")
  invited = c.enroll_student(enrolled, enrollment_state: "invited")
  out[:pending] = ecc.confirmation_code
  out[:invite] = invited.uuid
  managed, mcc = ccu("Pending Admin", "managed@example.com")
  sub.account_users.create!(user: managed)
  out[:managed] = mcc.confirmation_code
  outsider.update_columns(locale: "es", preferences: { default_notifications_disabled: true })
  [outsider, admin, student].each_with_index do |u, i|
    out[:"channel#{i}"] = u.communication_channels.create!(path: "confirm#{i}@example.com", workflow_state: "unconfirmed").confirmation_code
  end
  pre, pcc = ccu("Automatic Login", "auto@example.com")
  pre.pseudonyms.create!(account: root, unique_id: "auto@example.com", password_auto_generated: true)
  pre.update_column(:workflow_state, "pre_registered")
  out[:auto] = pcc.confirmation_code
  outsider.communication_channels.create!(path: "shared@example.com", workflow_state: "active")
  _, shared = ccu("Shared Login", "shared@example.com")
  out[:shared] = shared.confirmation_code
end
puts out.to_json

if ENV["APPEARANCE"] == "reset"
  new_login = teacher.communication_channels.create!(path: "new-login@example.org", path_type: "email", workflow_state: "unconfirmed")
  new_login.update_columns(confirmation_code: "reset-new", confirmation_code_expires_at: nil, build_pseudonym_on_confirm: true)
  email = student.communication_channels.first
  email.update_columns(confirmation_code: "reset-email", confirmation_code_expires_at: nil)
  other = student.communication_channels.create!(path: "15555551234", path_type: "sms", workflow_state: "unconfirmed")
  other.update_columns(confirmation_code: "reset-sms", confirmation_code_expires_at: nil)
  teacher.communication_channels.first.update_columns(confirmation_code: "reset-teacher", confirmation_code_expires_at: nil,
                                                       build_pseudonym_on_confirm: true, workflow_state: "unconfirmed")
  puts out.to_json
end

if ENV["APPEARANCE"] == "merge"
  root.enable_feature!(:self_service_user_merge)
  root.settings[:allow_additional_email_at_registration] = true
  root.save!
  [teacher, student].each do |u|
    u.communication_channels.create!(path: "same@example.org", workflow_state: "active")
  end
  _, multi = ccu("Multiple", "same@example.org")
  out[:multi] = multi.confirmation_code
  pre, auto = ccu("Auto Login", "auto@example.org")
  pre.pseudonyms.create!(account: root, unique_id: "auto@example.org", password_auto_generated: true)
  pre.update_column(:workflow_state, "pre_registered")
  auto.update_column(:workflow_state, "active")
  out[:auto] = auto.confirmation_code
  registered, = make_user(root, "Invited One")
  active = registered.communication_channels.create!(path: "same@example.org", workflow_state: "active")
  active.update_column(:confirmation_code, "active-invited")
  out[:active] = active.confirmation_code
  out[:transfer] = c.enroll_student(registered, enrollment_state: "invited").uuid
  pending, invite = ccu("Pending Invitation", "unclaimed@example.org")
  out[:new_user] = invite.confirmation_code
  out[:invitation] = c.enroll_student(pending, enrollment_state: "invited").uuid
  UserObservationLink.create!(student: pending, observer: observer, root_account: root)
  _, simple = ccu("New Without Enrollment", "new-merge@example.org")
  out[:simple] = simple.confirmation_code
  puts out.to_json
end
