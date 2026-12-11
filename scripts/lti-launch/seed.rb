# frozen_string_literal: true

# Seeds canvas_test_<SLOT> for the wave 22 lti-launch gate 1: LTI 1.3
# launches from external_tools#show and module items. Prints one JSON line.
require "json"

conn = ActiveRecord::Base.connection
tables = conn.tables - %w[schema_migrations ar_internal_metadata switchman_shards]
non_empty = tables.select { |t| conn.select_value("SELECT 1 FROM #{conn.quote_table_name(t)} LIMIT 1") }
conn.execute("TRUNCATE #{non_empty.map { |t| conn.quote_table_name(t) }.join(", ")} RESTART IDENTITY CASCADE") unless non_empty.empty?
Rails.cache.clear
Account.clear_special_account_cache!(force: true)
Setting.reset_cache!
RequestStore.clear!

Auditors::ActiveRecord::Partitioner::AUDITOR_CLASSES.each do |cls|
  CanvasPartman::PartitionManager.create(cls).create_partition(Time.utc(2026, 5, 4), graceful: true)
end

root = Account.default(force_create: true)
Account.site_admin(force_create: true)
root.update!(default_time_zone: "UTC")
Account.clear_special_account_cache!(force: true)

def make_user(root, name, sortable = nil)
  u = User.create!(name:, sortable_name: sortable, workflow_state: "registered")
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(" ", ".")}@example.com", password: "password123", password_confirmation: "password123")
  u.communication_channels.create!(path: p.unique_id, path_type: "email", workflow_state: "active")
  [u, p]
end

admin, admin_p = make_user(root, "Admin One")
root.account_users.create!(user: admin)
teacher, teacher_p = make_user(root, "Teacher One")
s1, s1_p = make_user(root, "Student One", "One, Student")
obs, obs_p = make_user(root, "Observer One")
_outsider, outsider_p = make_user(root, "Out Sider")
s1.pseudonyms.first.update!(sis_user_id: "SIS-S1")

sub = root.sub_accounts.create!(name: "Sub One")
course = sub.courses.create!(name: "Course One", course_code: "C1", workflow_state: "available", sis_source_id: "SIS-C1")
course.enroll_teacher(teacher, enrollment_state: "active")
course.enroll_student(s1, enrollment_state: "active")
course.enroll_user(obs, "ObserverEnrollment", enrollment_state: "active", associated_user_id: s1.id)

def lti13_key(account, scopes)
  key = DeveloperKey.new(account:, name: "Key #{scopes.size}", oidc_initiation_url: "https://tool13.example.com/login",
                         redirect_uris: ["https://tool13.example.com/launch"], scopes:, is_lti_key: true)
  key.generate_rsa_keypair!
  key.save!
  key.developer_key_account_bindings.first.update!(workflow_state: "on")
  reg = Lti::Registration.create!(name: key.name, account:, vendor: "Test", workflow_state: "on", admin_nickname: key.name,
                                  created_by: User.first, updated_by: User.first)
  key.update!(lti_registration: reg)
  key
end
ags = %w[https://purl.imsglobal.org/spec/lti-ags/scope/lineitem https://purl.imsglobal.org/spec/lti-ags/scope/score
         https://purl.imsglobal.org/spec/lti-nrps/scope/contextmembership.readonly]
key1 = lti13_key(root, [])
key2 = lti13_key(root, ags)

def tool13(context, key, name, privacy, settings)
  t = context.context_external_tools.create!(
    name:, consumer_key: "key", shared_secret: "secret", lti_version: "1.3", developer_key: key,
    url: "https://tool13.example.com/launch", domain: "tool13.example.com", privacy_level: privacy, settings:
  )
  if Lti::ContextControl.where(deployment_id: t.id).none?
    Lti::ContextControl.create!(registration: key.lti_registration, deployment: t, context:, available: true, workflow_state: "active")
  end
  t
end
ctool = tool13(course, key1, "Course 13", "public", {
                 "custom_fields" => { "plain" => "v", "uid" => "$Canvas.user.id", "full" => "$Person.name.full",
                                      "given" => "$Person.name.given", "fam" => "$Person.name.family",
                                      "ctx" => "$Context.title", "lab" => "$com.instructure.contextLabel",
                                      "cid" => "$Canvas.course.id", "root" => "$Canvas.root_account.id",
                                      "dom" => "$Canvas.api.domain", "sub" => "a ${Canvas.user.id} b ${1x} c",
                                      "acct" => "$Canvas.account.id" },
                 "course_navigation" => { "text" => "C13 Nav", "custom_fields" => { "Nav-Key" => "nav" }, "selection_height" => "300px" },
                 "account_navigation" => { "text" => "C13 Acct" }
               })
atool = tool13(sub, key2, "Sub 13", "name_only", {
                 "course_navigation" => { "text" => "S13 Nav", "target_link_uri" => "https://tool13.example.com/nav", "display_type" => "full_width" },
                 "link_selection" => { "text" => "S13 Link", "message_type" => "LtiResourceLinkRequest" }
               })
rtool = tool13(root, key1, "Perm 13", "email_only", {
                 "course_navigation" => { "text" => "P13 Nav", "required_permissions" => "manage_course_content_add" },
                 "account_navigation" => { "text" => "P13 Acct", "required_permissions" => "manage_account_settings" }
               })
etool = tool13(root, key1, "Editor 13", "anonymous", {
                 "editor_button" => { "text" => "E13", "icon_url" => "https://tool13.example.com/i.png" },
                 "course_navigation" => { "text" => "E13 Nav", "message_type" => "LtiDeepLinkingRequest" },
                 "account_navigation" => { "text" => "E13 Acct", "custom_fields" => { "acct" => "$Canvas.user.id", "lab" => "$com.instructure.contextLabel", "ctx" => "$Context.title", "cn" => "x${com.instructure.contextLabel}y" }, "display_type" => "borderless" },
                 "user_navigation" => { "text" => "E13 User", "target_link_uri" => "https://tool13.example.com/user" }
               })

# a 1.3 tool whose only control is unavailable: `filter_by_unavailable_context_controls`
htool = tool13(root, key1, "Hidden 13", "public", { "course_navigation" => { "text" => "H13 Nav" } })
htool.update_columns(domain: "hidden13.example.com", url: "https://hidden13.example.com/h")
Lti::ContextControl.where(deployment_id: htool.id).update_all(available: false)
root.enable_feature!(:lti_registrations_next)

# 1.1 tools Rails can't sign a launch for (`InvalidLaunchUrlError`)
tool11 = lambda do |context, name, url, domain|
  t = context.context_external_tools.create!(name:, consumer_key: "k11", shared_secret: "s11", url: "https://tool11.example.com/x",
                                             privacy_level: "public",
                                             settings: { "course_navigation" => { "text" => name }, "account_navigation" => { "text" => name },
                                                         "user_navigation" => { "text" => name } })
  t.update_columns(url:, domain:)
  t
end
badtool = tool11.call(root, "Bad URL 11", "https://tool11.example.com/a b", nil)
domtool = tool11.call(root, "Domain 11", nil, "tool11.example.com")

# module items launching 1.3 tools
mod = course.context_modules.create!(name: "Mod One")
item_link = mod.add_item(type: "context_external_tool", id: ctool.id, url: "https://tool13.example.com/item", title: "Item Link")
item_bare = mod.add_item(type: "context_external_tool", id: atool.id, url: "https://tool13.example.com/bare", title: "Item Bare")
rl = Lti::ResourceLink.create!(context_external_tool: ctool, context: course, url: "https://tool13.example.com/item",
                               custom: { "linkc" => "lv" }, title: "RL Title")
item_link.update_columns(associated_asset_type: "Lti::ResourceLink", associated_asset_id: rl.id)
item_bare.update_columns(associated_asset_type: nil, associated_asset_id: nil)
[item_link, item_bare].each(&:publish!)
mod.update!(workflow_state: "active")
[course, root, sub].each { |c| c.update_columns(lti_context_id: nil) }
# the teacher launched before (`opaque_identifier_for` saved an id); s1 never has
[teacher, s1, admin].each { |u| u.update_columns(lti_context_id: nil) }
teacher.update_columns(lti_context_id: "teacher-lti-context-id")

Delayed::Job.delete_all

exp = Time.utc(2030, 1, 1)
hint = ->(type, id) { Canvas::Security.create_jwt({ verifier: "nope", canvas_domain: "www.example.com", context_type: type, context_id: id }, exp) }
hints = { hint_bad_course: hint.call("Course", 999_999), hint_bad_account: hint.call("Account", 999_999),
          hint_course: hint.call("Course", course.global_id) }

puts JSON.generate(
  root: root.id, sub: sub.id, course: course.id, ctool: ctool.id, atool: atool.id, rtool: rtool.id, etool: etool.id, htool: htool.id, badtool: badtool.id, domtool: domtool.id,
  item_link: item_link.id, item_bare: item_bare.id, rl: rl.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, obs_p: obs_p.id, outsider_p: outsider_p.id,
  s1_id: s1.id, teacher_id: teacher.id, admin_id: admin.id, key1: key1.global_id, **hints
)
