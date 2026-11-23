# Runs under `rails runner` (test env) for http-diff.sh. Empties canvas_test,
# then builds accounts, users with tokens, a course, and random flags, and
# prints the ids and tokens as JSON.
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

seed = Integer(ARGV[0] || 1)
rng = Random.new(seed)
conn = ActiveRecord::Base.connection
probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
  "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
end
dirty = conn.select_values(probe.join(" UNION ALL "))
conn.transaction do
  conn.execute("SET LOCAL session_replication_role = replica")
  dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
end
Account.ensure_dummy_root_account
  # the harness flushes Redis before each example; do the same so no cached
  # special-account id outlives the rows
  Rails.cache.clear
  LocalCache.reset
  MultiCache.reset
  Setting.reset_cache!
  Account.clear_special_account_cache!(force: true)

site_admin = Account.site_admin
root = Account.default
sub = root.sub_accounts.create!(name: "sub", root_account: root)
subsub = sub.sub_accounts.create!(name: "subsub", root_account: root)
course = Course.create!(account: sub, root_account: root, name: "c", workflow_state: "available")
unpublished = Course.create!(account: sub, root_account: root, name: "u")

def user_with_token(name)
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "#{name}@example.com", account: Account.default)
  [u, u.access_tokens.create!(purpose: "test").full_token]
end
admin, admin_tok = user_with_token("admin")
root.account_users.create!(user: admin)
sa, sa_tok = user_with_token("siteadmin")
site_admin.account_users.create!(user: sa)
teacher, teacher_tok = user_with_token("teacher")
course.enroll_teacher(teacher, enrollment_state: "active")
unpublished.enroll_teacher(teacher, enrollment_state: "active")
student, student_tok = user_with_token("student")
course.enroll_student(student, enrollment_state: "active")

contexts = [site_admin, root, sub, subsub, course, unpublished, admin, teacher]
live = Feature.definitions.values.reject { |fd| fd.equal?(Feature::DISABLED_FEATURE) }
200.times do
  fd = live.sample(random: rng)
  ctx = contexts.select { |c| fd.applies_to_object(c) }.sample(random: rng)
  next unless ctx

  states = ctx.is_a?(Account) ? %w[off on allowed allowed_on] : %w[off on]
  flag = ctx.feature_flags.find_or_initialize_by(feature: fd.feature)
  flag.state = states.sample(random: rng)
  flag.save
end
hidden = live.find { |fd| fd.hidden? && fd.applies_to == "RootAccount" }.feature
shadow = live.find { |fd| fd.shadow? && %w[Account Course].include?(fd.applies_to) }.feature

puts JSON.generate({
                     site_admin: site_admin.id, root: root.id, sub: sub.id, subsub: subsub.id,
                     course: course.id, unpublished: unpublished.id,
                     admin: admin_tok, siteadmin: sa_tok, teacher: teacher_tok, student: student_tok,
                     teacher_id: teacher.id, student_id: student.id,
                     hidden:, shadow:
                   })
