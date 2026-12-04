# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the routes-unreg-b gate 1: a course with a
# teacher, two students, an outsider and an account admin, offline web
# exports on, web zip exports, progresses and stored JWKs. Prints one JSON line.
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
root.settings[:enable_offline_web_export] = true
root.save!
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})

def make_user(root, name)
  u = User.create!(name:, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One")
s2, s2_p = make_user(root, "Student Two")
outsider, outsider_p = make_user(root, "Out Sider")
admin, admin_p = make_user(root, "Ad Min")
root.account_users.create!(user: admin)

course = root.courses.create!(name: "Course One", workflow_state: "available")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_student(s2, enrollment_state: "active")
course2 = root.courses.create!(name: "No Export", workflow_state: "available")
course2.settings = course2.settings.merge(enable_offline_web_export: false)
course2.save!
course2.enroll_student(s1, enrollment_state: "active")

def web_zip(course, user, state)
  ce = course.content_exports.create!(user:, export_type: "common_cartridge", workflow_state: "exported")
  wz = WebZipExport.create!(course:, user:, content_export: ce, workflow_state: state)
  wz.job_progress || wz.create_job_progress(completion: 0, tag: "web_zip_export", user:)
  wz
end
wz1 = web_zip(course, s1, "generated")
wz1b = web_zip(course, s1, "created")
wz2 = web_zip(course, s2, "generated")
att = course.attachments.create!(uploaded_data: StringIO.new("zipdata"), filename: "course.zip", display_name: "course.zip", content_type: "application/zip", user: s1)
att.update_columns(context_type: "EpubExport", context_id: wz1.id, content_type: "application/zip")
wzt = web_zip(course, teacher, "failed")

prog_s1 = Progress.create!(context: course, tag: "gate", user: s1, workflow_state: "running")
prog_t = Progress.create!(context: course, tag: "gate", user: teacher, workflow_state: "queued", message: "old")
prog_none = Progress.create!(context: course, tag: "gate", workflow_state: "queued")
prog_done = Progress.create!(context: course, tag: "gate", user: s1, workflow_state: "completed", results: { a: 1 })

kp = ->(t) { CanvasSecurity::RSAKeyPair.new.to_jwk.merge(kid: "#{t.utc.iso8601}_#{SecureRandom.uuid}").to_json }
now = Time.now.utc
Setting.set("dynamic_settings:store/canvas/lti-keys/jwk-past.json", kp.call(now - 40.days))
Setting.set("dynamic_settings:store/canvas/lti-keys/jwk-present.json", kp.call(now))
Setting.set("dynamic_settings:store/canvas/oauth2-asymmetric/jwk-present.json", kp.call(now))
Setting.set("public_jwk_cache_age_in_seconds", "1234")

pairing = root.temporary_enrollment_pairings.create!(created_by: admin, ending_enrollment_state: "completed")
pairing2 = root.temporary_enrollment_pairings.create!(created_by: admin)
course3 = root.courses.create!(name: "Deleted", workflow_state: "deleted")
course.enable_feature!(:smart_search) rescue nil
course2.disable_feature!(:smart_search) rescue nil

sa, sa_p = make_user(root, "Site Admin")
Account.site_admin.account_users.create!(user: sa)
msg = Message.create!(user: s1, subject: "Hello <b>", body: "Body text", to: "s1@example.com", from_name: "Canvas", workflow_state: "sent", path_type: "email", notification_name: "Test")
msg2 = Message.create!(user: s2, subject: "Other", body: "x", to: "s2@example.com", workflow_state: "sent", path_type: "email")
state_q = Canvas::Security.create_jwt({ redirect_uri: "https://example.org/cb?x=1" })
state_nq = Canvas::Security.create_jwt({ redirect_uri: "https://example.org/cb" })
state_exp = Canvas::Security.create_jwt({ redirect_uri: "https://example.org/cb" }, 1.hour.ago)
batch = root.sis_batches.create!(workflow_state: "imported", user: admin, data: {})
term = root.enrollment_terms.create!(name: "Fall")

sub1 = root.sub_accounts.create!(name: "beta Sub")
sub2 = root.sub_accounts.create!(name: "Alpha Sub")
sub10 = root.sub_accounts.create!(name: "Sub 10")
sub9 = root.sub_accounts.create!(name: "Sub 9")
subsub = sub1.sub_accounts.create!(name: "Deep")
sub_del = root.sub_accounts.create!(name: "Gone", workflow_state: "deleted")
sub1.courses.create!(name: "Sub course", workflow_state: "available")
other_root = Account.create!(name: "Other Root")
tok_pending = AccessToken.create!(user: s1, developer_key: DeveloperKey.default, purpose: "pend", workflow_state: "pending")
tok_active = AccessToken.create!(user: s1, developer_key: DeveloperKey.default, purpose: "act")
tok_other = AccessToken.create!(user: s2, developer_key: DeveloperKey.default, purpose: "other", workflow_state: "pending")

OUT = { sub1: sub1.id, subsub: subsub.id, sub_del: sub_del.id, other_root: other_root.id,
       tok_pending: tok_pending.id, tok_active: tok_active.id, tok_other: tok_other.id, sa_p: sa_p.id, msg: msg.id, msg2: msg2.id, s1_user: s1.id, state_q:, state_nq:, state_exp:, batch: batch.id, term: term.id, pairing: pairing.id, pairing2: pairing2.id, course3: course3.id, root: root.id, account: root.id, course: course.id, course2: course2.id,
       teacher_p: teacher_p.id, s1_p: s1_p.id, s2_p: s2_p.id, outsider_p: outsider_p.id, admin_p: admin_p.id,
       wz1: wz1.id, wz1b: wz1b.id, wz2: wz2.id, wzt: wzt.id, att: att.id,
       prog_s1: prog_s1.id, prog_t: prog_t.id, prog_none: prog_none.id, prog_done: prog_done.id }
puts OUT.to_json
