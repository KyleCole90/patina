# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for w28-proxies-grading gate 1 cases.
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
site_admin = Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
student, student_p = make_user(root, "Student One")
course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(student, enrollment_state: "active")
assignment = course.assignments.create!(title: "Upload", submission_types: "online_upload", workflow_state: "published")
lo = course.created_learning_outcomes.create!(short_description: "Delete me")
alo = root.created_learning_outcomes.create!(short_description: "Delete me too")
store = EnhancedCookieStore.new(Rails.application, Rails.application.config.session_options.merge(secret: ENV.fetch("CANVAS_SESSION_SECRET")))
session = { "session_id" => SecureRandom.hex(16), "pending_otp" => true }
cookie = "_normandy_session=#{Rack::Utils.escape(store.send(:marshal, session, expire_after: 1.day))}"
puts({cookie: cookie, root: root.id, course: course.id, assignment: assignment.id, teacher_p: teacher_p.id, student_p: student_p.id, admin_p: admin_p.id, lo: lo.id, alo: alo.id}.to_json)
