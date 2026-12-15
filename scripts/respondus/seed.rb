# frozen_string_literal: true

# Gate 1 seed for respondus: the spec's before block (both plugins on, a
# teacher with a quiz and a bank), plus a second user, a student, a token,
# a concluded teacher course and a delegated-auth account toggle.
require "json"
conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(name: "Default Account")
root.authentication_providers.create!(auth_type: "canvas") unless root.authentication_providers.active.exists?
s = PluginSetting.new(name: "qti_converter")
s.settings = Canvas::Plugin.find("qti_converter").default_settings.merge({ enabled: "true" })
s.save!
s = PluginSetting.new(name: "respondus_soap_endpoint")
s.settings = { enabled: ENV.fetch("RESPONDUS_ENABLED", "true") }
s.save!
mk = lambda do |name, pw|
  u = User.create!(name:, workflow_state: "registered")
  [u, u.pseudonyms.create!(account: root, unique_id: "#{name.downcase}@example.com", password: pw, password_confirmation: pw)]
end
t, t_p = mk.call("Nobody", "asdfasdf")
t2, = mk.call("Nobody2", "test1234")
st, = mk.call("Student", "studpass1")
course = Course.create!(name: "value for name", account: root)
course.enroll_teacher(t).accept
c2 = Course.create!(name: "Second <&> course", account: root, workflow_state: "available")
c2.enroll_teacher(t, enrollment_state: "active")
c2.enroll_student(st, enrollment_state: "active")
c3 = Course.create!(name: "Third \"course\" 'é' 日本\r\ttab", account: root)
c3.enroll_ta(t, enrollment_state: "active")
quiz = Quizzes::Quiz.create!(title: "quiz1", context: course)
orphan = course.quizzes.create!(title: "No assignment", quiz_type: "practice_quiz")
orphan.update_columns(quiz_type: "assignment")
Quizzes::Quiz.create!(title: "quiz0 & <b>", context: course)
Quizzes::Quiz.create!(title: "gone", context: course).destroy
bank = AssessmentQuestionBank.create!(title: "questionbank1", context: course)
AssessmentQuestionBank.create!(title: "another bank", context: course)
# CAS first, Canvas second: delegated, and passwords still work
root2 = Account.create!(name: "CAS root")
root2.authentication_providers.create!(auth_type: "cas", auth_base: "localhost").update_columns(position: 0)
# CAS only: delegated, and no password works
root3 = Account.create!(name: "CAS only")
root3.authentication_providers.create!(auth_type: "cas", auth_base: "localhost")
root3.authentication_providers.where(auth_type: "canvas").update_all(workflow_state: "deleted")
c3u = User.create!(name: "Cas3", workflow_state: "registered")
c3u.pseudonyms.create!(account: root3, unique_id: "cas3@example.com", password: "caspass1", password_confirmation: "caspass1")
cu = User.create!(name: "Cas", workflow_state: "registered")
cu.pseudonyms.create!(account: root2, unique_id: "cas@example.com", password: "caspass1", password_confirmation: "caspass1")
if ENV["RESPONDUS_LDAP_HOST"].present?
  root.enable_feature!(:persist_inferred_authentication_providers)
  ap = root.authentication_providers.new(auth_type: "ldap", auth_host: ENV.fetch("RESPONDUS_LDAP_HOST"),
                                         auth_port: 389, auth_base: "dc=example,dc=com", auth_filter: "(uid={{login}})",
                                         auth_username: "cn=admin,dc=example,dc=com", auth_password: "adminpw")
  ap.save!(validate: false)
  %w[ldapuser1 ldapuser2 nomail].each do |name|
    person = User.create!(name:, workflow_state: "registered")
    person.pseudonyms.create!(account: root, unique_id: name, password: "localpass", password_confirmation: "localpass",
                              authentication_provider: (ap unless name == "ldapuser2"))
    person.communication_channels.create!(path: "#{name}@example.com", path_type: "email", workflow_state: "active")
  end
end
if ENV["RESPONDUS_ACCOUNT_TESTS"] == "1"
  owner, login = mk.call("Legacy", "original1")
  login.update_columns(authentication_provider_id: nil,
                       crypted_password: Authlogic::CryptoProviders::Sha512.encrypt("original1", login.password_salt))
  root.enable_feature!(:persist_inferred_authentication_providers)
  c2.enroll_teacher(owner, enrollment_state: "active").enrollment_state.update_columns(state_is_current: false, state: "pending_active")
  c3.enroll_teacher(owner, enrollment_state: "active").enrollment_state.delete
  course.enroll_teacher(owner, enrollment_state: "active").enrollment_state.update_columns(access_is_current: false, restricted_access: true)
  owner.communication_channels.create!(path: "shared@example.com", path_type: "email", workflow_state: "active")
  other = User.create!(name: "Pending", workflow_state: "creation_pending")
  other.communication_channels.create!(path: "shared@example.com", path_type: "email", workflow_state: "unconfirmed")
  c2.enroll_teacher(other, enrollment_state: "invited")
end
key = DeveloperKey.create!(name: "Test Key")
tok = AccessToken.create!(user: t, developer_key: key)
mig = lambda do |state, assets|
  cm = ContentMigration.create!(context: course, user: t)
  cm.migration_settings[:imported_assets] = assets unless assets.nil?
  cm.workflow_state = state
  cm.save!
  cm
end
cm_done = mig.call("imported", { "Quizzes::Quiz" => "xyz", "AssessmentQuestionBank" => "qwe" })
cm_pending = mig.call("importing", nil)
cm_failed = mig.call("failed", {})
cm_int = mig.call("imported", { "Quizzes::Quiz" => 5 })
v = ActiveSupport::MessageVerifier.new(Canvas::Security.encryption_key, digest: "SHA1")
ctx = lambda do |cm, type, sel = [course.id.to_s]|
  v.generate({ "user_id" => t.id, "selection_state" => sel, "pending_migration_id" => cm, "pending_migration_itemType" => type })
end
linked = "linked value"
contexts = {
  linked: v.generate({ "user_id" => t.id, "extra" => [linked, linked] }),
  purpose: v.generate({ "user_id" => t.id }, purpose: "elsewhere"),
  expired: v.generate({ "user_id" => t.id }, expires_at: Time.utc(2024, 1, 1)),
  expiring: v.generate({ "user_id" => t.id }, expires_at: Time.utc(2030, 1, 1)),
  poll_done: ctx.call(cm_done.id, "quiz"), poll_done_qdb: ctx.call(cm_done.id, "qdb"),
  poll_pending: ctx.call(cm_pending.id, "quiz"), poll_failed: ctx.call(cm_failed.id, "quiz"),
  poll_int: ctx.call(cm_int.id, "quiz"), poll_missing: ctx.call(999_999, "quiz"),
  poll_other_type: ctx.call(cm_done.id, "course"), poll_no_sel: ctx.call(cm_done.id, "quiz", []),
  two_sel: v.generate({ "user_id" => t.id, "selection_state" => [course.id.to_s, c2.id.to_s] }),
  nil_sel: v.generate({ "user_id" => t.id, "selection_state" => nil, "extra" => [1, "x".b, nil, true] }),
  big_uid: v.generate({ "user_id" => 10_000_000_000_001 }),
  str_uid: v.generate({ "user_id" => t.id.to_s }),
  gone_course: v.generate({ "user_id" => t.id, "selection_state" => ["424242"] }),
}
puts JSON.generate({ root: root.id, t: t.id, t_p: t_p.id, t2: t2.id, st: st.id, course: course.id, c2: c2.id, c3: c3.id,
                     quiz: quiz.id, orphan: orphan.id, bank: bank.id, token: tok.full_token, root2: root2.id, root3: root3.id, contexts: })
