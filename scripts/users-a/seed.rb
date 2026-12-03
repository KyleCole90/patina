# users-a gate 1 seed: a registered student, a Student View student,
# and session tokens with and without the remember-me flag.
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

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
course = root.courses.create!(name: "SV Course", course_code: "SV101", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
twin = User.create!(name: "Student One", workflow_state: "registered")
course.enroll_student(twin, enrollment_state: "active")
# move the first student's row to the end of the heap
Enrollment.where(user: s1, course:).update_all(updated_at: Time.now.utc)
unreg = User.create!(name: "Pending One", workflow_state: "pre_registered")
unreg_p = unreg.pseudonyms.create!(account: root, unique_id: "pending@example.com", password: "password123", password_confirmation: "password123")
admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
gone = User.create!(name: "deleted user")
gone.pseudonyms.create!(account: root, unique_id: "deleted@example.com")
gone.destroy
Notification.create!(name: "New Announcement", category: "Announcement")
Notification.create!(name: "Announcement Created By You", category: "Announcement")
# self-observe needs a common root account to reach `create!`
User.update_account_associations([s1.id])
code = ObserverPairingCode.create!(user: s1, expires_at: 1.day.from_now, code: "abc123")
fake = course.student_view_student
fake_p = fake.pseudonyms.first || fake.pseudonyms.create!(account: root, unique_id: "fake@example.com")

puts({
  root: root.id,
  course: course.id,
  teacher: teacher.id, teacher_p: teacher_p.id,
  s1: s1.id, s1_p: s1_p.id,
  fake: fake.id, fake_p: fake_p.id,
  admin: admin.id, admin_p: admin_p.id,
  unreg: unreg.id, unreg_p: unreg_p.id,
  s1_cc: s1.communication_channels.first.id,
  code: code.code,
  st_s1: SessionToken.new(s1_p.global_id, used_remember_me_token: false).to_s,
  st_s1_rm: SessionToken.new(s1_p.global_id, used_remember_me_token: true).to_s,
  st_fake_rm: SessionToken.new(fake_p.global_id, used_remember_me_token: true).to_s,
}.to_json)
