# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for helpers-misc Gate 1.
# Prints one JSON line with ids and access tokens.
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

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

out = { root: root.id }
admin, out[:admin_p] = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, out[:teacher_p] = make_user(root, "Teacher One")
student, out[:student_p] = make_user(root, "Student One")
out[:admin_p] = out[:admin_p].id
out[:teacher_p] = out[:teacher_p].id
out[:student_p] = out[:student_p].id
out[:admin_token] = admin.access_tokens.create!(purpose: "gate").full_token
out[:teacher_token] = teacher.access_tokens.create!(purpose: "gate").full_token

# EnrollmentState rows a read finds stale (`ensure_current_state`).
# Requests run at 2026-05-04T12:00Z (X-Canvas-Test-Now).
# courses#index creates it lazily; out of scope here
root.manually_created_courses_account
sub = root.sub_accounts.create!(name: "Sub")
sub.settings[:restrict_student_future_view] = { value: true, locked: false }
sub.save!
def course(acct, name, **attrs)
  c = acct.courses.create!(name:, workflow_state: "available", **attrs)
  c
end
c_open = course(root, "Open Course")
c_future = course(root, "Future Course", restrict_enrollments_to_course_dates: true,
                  start_at: Time.utc(2026, 6, 1), conclude_at: Time.utc(2026, 8, 1))
c_future.restrict_student_future_view = true
c_future.save!
c_future2 = course(sub, "Future Sub Course", restrict_enrollments_to_course_dates: true,
                   start_at: Time.utc(2026, 6, 1), conclude_at: Time.utc(2026, 8, 1))
c_past = course(root, "Past Course", restrict_enrollments_to_course_dates: true,
                start_at: Time.utc(2026, 1, 1), conclude_at: Time.utc(2026, 4, 1))
c_access = course(root, "Access Course")
c_fresh = course(root, "Fresh Course")
[c_open, c_future, c_future2, c_past, c_access, c_fresh].each do |c|
  c.enroll_teacher(teacher, enrollment_state: "active")
  c.enroll_student(student, enrollment_state: "active")
end
sv = c_future.student_view_student
out[:courses] = [c_open, c_future, c_future2, c_past, c_access, c_fresh].map(&:id)
es = ->(c, u) { Enrollment.find_by!(course: c, user: u).enrollment_state }
es.(c_open, student).update_columns(state: "active", state_is_current: false)
es.(c_future, student).update_columns(state: "active", state_is_current: false, access_is_current: true)
es.(c_future2, student).update_columns(state: "active", state_is_current: false, access_is_current: true)
es.(c_future, teacher).update_columns(state: "active", state_is_current: false)
es.(c_past, student).update_columns(state: "active", state_is_current: true, access_is_current: true,
                                    state_valid_until: Time.utc(2026, 4, 1))
es.(c_access, student).update_columns(state: "active", state_is_current: true, access_is_current: false)
es.(c_fresh, student).update_columns(state: "active", state_is_current: true, access_is_current: true,
                                     state_valid_until: nil, restricted_access: false)
Enrollment.find_by!(course: c_future, user: sv).enrollment_state.update_columns(state: "active", state_is_current: false)
out[:sv_p] = sv.pseudonym&.id
out[:student] = student.id
out[:teacher] = teacher.id
outsider, out[:outsider_p] = make_user(root, "Outsider One")
out[:outsider_p] = out[:outsider_p].id
puts out.to_json
