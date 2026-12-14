# frozen_string_literal: true
# Twin fixtures (side a for Rails, b for Rust) for Enrollment Invitation,
# Registration, Notification and Accepted.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map { |t| "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})" }
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
Rails.cache.clear; LocalCache.reset; MultiCache.reset; Setting.reset_cache!
Account.clear_special_account_cache!(force: true); RequestCache.clear
now = Time.utc(2026, 11, 23, 12, 0, 0)
root = Account.default
root.settings[:self_enrollment] = "any"
root.save!
inv = Notification.create!(name: "Enrollment Invitation", category: "Invitation")
Notification.create!(name: "Enrollment Registration", category: "Registration")
Notification.create!(name: "Enrollment Notification")
acc = Notification.create!(name: "Enrollment Accepted")
def mk(name, root, state: "registered", cc: "active", login: true)
  u = User.create!(name: name, workflow_state: state)
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: root) if login
  c = u.communication_channels.create!(path: "#{name}@example.com")
  c.confirm! if cc == "active"
  u
end
sides = %w[a b].to_h do |side|
  course = Course.create!(name: "Course #{side}", account: root, workflow_state: "available")
  teacher = mk("teacher#{side}", root)
  course.enroll_teacher(teacher, enrollment_state: "active")
  sc = Course.create!(name: "Self #{side}", account: root, workflow_state: "available", self_enrollment: true)
  sc.enroll_teacher(teacher, enrollment_state: "active")
  teacher2 = mk("teachertwo#{side}", root)
  sc.enroll_teacher(teacher2, enrollment_state: "active")
  teacher2.communication_channels.first.notification_policies.find_or_initialize_by(notification: acc).update!(frequency: "immediately")
  limited = mk("limited#{side}", root)
  other_sec = sc.course_sections.create!(name: "Other #{side}")
  sc.enroll_teacher(limited, enrollment_state: "active", section: other_sec, limit_privileges_to_course_section: true)
  inv1 = mk("invone#{side}", root)
  inv2 = mk("invtwo#{side}", root)
  inv2.communication_channels.first.notification_policies.find_or_initialize_by(notification: inv).update!(frequency: "daily")
  prereg = mk("prereg#{side}", root, state: "pre_registered", cc: "unconfirmed")
  act = mk("act#{side}", root)
  quiet = mk("quiet#{side}", root)
  obs = mk("obs#{side}", root)
  selfie = mk("selfie#{side}", root)
  eu1 = mk("euone#{side}", root)
  eu2 = mk("eutwo#{side}", root, state: "pre_registered", cc: "unconfirmed")
  oc = Course.create!(name: "Offer #{side}", account: root, workflow_state: "claimed")
  oc.enroll_teacher(teacher, enrollment_state: "active")
  offeree = mk("offeree#{side}", root)
  Enrollment.suspend_callbacks(:broadcast_notifications) { oc.enroll_student(offeree, no_notify: true) }
  rs = mk("resend#{side}", root)
  rse = course.enroll_student(rs, enrollment_state: "invited", no_notify: true)
  [side, { course: course.id, sc: sc.id, oc: oc.id, code: sc.self_enrollment_code, teacher: teacher.id,
           tp: teacher.pseudonyms.first.id, sp: selfie.pseudonyms.first.id,
           inv1: inv1.id, inv2: inv2.id, prereg: prereg.id, act: act.id, quiet: quiet.id, obs: obs.id,
           eu1: "#{eu1.id}_#{Digest::SHA256.hexdigest(eu1.uuid)}", eu2: "#{eu2.id}_#{Digest::SHA256.hexdigest(eu2.uuid)}",
           role: Role.get_built_in_role("StudentEnrollment", root_account_id: root.id).id,
           rs: rs.id, rse: rse.id }]
end
puts({ now: now.iso8601, sides: sides }.to_json)
