# Seeds canvas_test_$SLOT for gate 1 of Names and Roles, LTI progress and
# notice handlers (progress_diff.py and pns_diff.py use it too). Per server: a
# course with three students (one with an email, one with a past LTI id),
# a user enrolled as teacher and TA, an inactive student, a public and an
# anonymous LTI 1.3 tool, and tokens: NRPS scope, AGS only, expired, and
# another root account's key. Opaque ids are set so reads don't write.
require "json"
tag = SecureRandom.hex(4)
now = Time.now.to_i
nrps = TokenScopes::LTI_NRPS_V2_SCOPE
prog = TokenScopes::LTI_AGS_SHOW_PROGRESS_SCOPE
pns = TokenScopes::LTI_PNS_SCOPE
eula = TokenScopes::LTI_EULA_USER_SCOPE
deployment = TokenScopes::LTI_EULA_DEPLOYMENT_SCOPE
look = TokenScopes::LTI_ACCOUNT_LOOKUP_SCOPE
ffs = TokenScopes::LTI_SHOW_FEATURE_FLAG_SCOPE
ds = %w[create show update list destroy].map { |x| "https://canvas.instructure.com/lti/data_services/scope/#{x}" }
apr = [TokenScopes::LTI_ASSET_REPORT_SCOPE, TokenScopes::LTI_ASSET_READ_ONLY_SCOPE]
aet = %w[list show create destroy].map { |x| "https://canvas.instructure.com/lti/account_external_tools/scope/#{x}" }
scopes = [nrps, prog, pns, eula, deployment, look, ffs, *ds, *aet, *apr]
Account.default.enable_feature!(:lti_asset_processor)
mint = lambda do |dk, scopes, **over|
  Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: dk.global_id, aud: "http://www.example.com/login/oauth2/token",
                                iat: now, exp: now + 3600, jti: SecureRandom.uuid, scopes: scopes.join(" ") }.merge(over).compact)
end
registration = lambda do |account, name, admin, privacy|
  config = { title: name, description: "NRPS", target_link_uri: "http://nrps.example.com/launch",
             oidc_initiation_url: "http://nrps.example.com/login", public_jwk_url: "http://nrps.example.com/jwks",
             redirect_uris: ["http://nrps.example.com/launch"], scopes:, domain: "nrps.example.com", privacy_level: privacy,
             launch_settings: { text: "NRPS" }, placements: [{ placement: "link_selection", message_type: "LtiResourceLinkRequest" }] }
  reg = Lti::CreateRegistrationService.call(account:, created_by: admin, registration_params: { name: },
                                            configuration_params: config, overlay_params: {},
                                            developer_key_params: { is_lti_key: true, public_jwk_url: "http://nrps.example.com/jwks", name:, scopes: })
  reg.deployments.first.context_controls.first.update!(available: true)
  Lti::AccountBindingService.call(account:, registration: reg, user: admin, workflow_state: :on)
  reg
end
out = {}
%w[rails rust].each do |side|
  course = Account.default.courses.create!(name: "NRPS #{tag}", course_code: "NRPS", workflow_state: "available")
  students = (1..3).map { |i| User.create!(name: "Nrps Student#{i}").tap { |u| course.enroll_student(u, enrollment_state: "active") } }
  students[0].communication_channels.create!(path: "nrps1-#{tag}@example.com", path_type: "email").confirm!
  UserPastLtiId.create!(user: students[1], context: course, user_lti_id: "past-#{side}-#{tag}", user_lti_context_id: "pastctx-#{side}-#{tag}", user_uuid: "pastuuid")
  inactive = User.create!(name: "Nrps Inactive").tap { |u| course.enroll_student(u, enrollment_state: "inactive") }
  staff = User.create!(name: "Nrps Staff")
  course.enroll_teacher(staff, enrollment_state: "active")
  course.enroll_ta(staff, enrollment_state: "active", allow_multiple_enrollments: true)
  admin = User.create!(name: "NRPS Admin")
  pub = registration.call(Account.default, "NRPS public #{tag}", admin, "public")
  pub.update_column(:lock_deploying, false)
  anon = registration.call(Account.default, "NRPS anon #{tag}", admin, "anonymous")
  other = registration.call(Account.create!(name: "NRPS other #{tag}"), "NRPS other #{tag}", admin, "public")
  t_pub, t_anon = pub.deployments.first, anon.deployments.first
  a = course.assignments.create!(title: "NRPS a", points_possible: 10, submission_types: "external_tool",
                                 external_tool_tag_attributes: { url: t_pub.url, content: t_pub }, workflow_state: "published")
  b = course.assignments.create!(title: "NRPS b", points_possible: 10, submission_types: "external_tool",
                                 external_tool_tag_attributes: { url: t_anon.url, content: t_anon }, workflow_state: "published")
  plain = course.assignments.create!(title: "NRPS plain", points_possible: 1)
  fixed = Time.zone.parse("2026-12-01T12:00:00Z")
  mk = ->(ctx, state, **o) { Progress.create!(context: ctx, tag: "nrps_test", workflow_state: state, completion: 50, created_at: fixed, updated_at: fixed, **o) }
  p_run = mk.call(a, "running", results: { x: 1 })
  p_done = mk.call(a, "completed", results: { "ok" => [1, 2] }, message: "done")
  p_anon = mk.call(b, "queued")
  p_plain = mk.call(plain, "queued")
  p_course = mk.call(course, "queued")
  t_pub.lti_notice_handlers.create!(notice_type: "LtiContextCopyNotice", url: "http://nrps.example.com/ccn", account: Account.default, max_batch_size: 20)
  ap = Lti::AssetProcessor.create!(assignment: a, context_external_tool: t_pub, url: "http://nrps.example.com/ap", title: "AP")
  ap_anon = Lti::AssetProcessor.create!(assignment: b, context_external_tool: t_anon, url: "http://nrps.example.com/ap2", title: "AP2")
  hw = a.submit_homework(students[0], submission_type: "online_text_entry", body: "<p>essay</p>")
  asset = Lti::Asset.find_or_create_by!(submission: hw, submission_attempt: hw.attempt)
  b_sub = b.submit_homework(students[0], submission_type: "online_text_entry", body: "other")
  asset_b = Lti::Asset.find_or_create_by!(submission: b_sub, submission_attempt: b_sub.attempt)
  t_anon.lti_notice_handlers.create!(notice_type: "LtiContextCopyNotice", url: "http://nrps.example.com/ccn", account: Account.default)
  t_anon.lti_asset_processor_eula_acceptances.create!(user: students.last, accepted: true, timestamp: fixed)
  Lti::AssetReport.create!(asset: asset_b, asset_processor: ap_anon, processing_progress: "Processed",
                           report_type: "sample", priority: 0, timestamp: fixed, visible_to_owner: true)
  asset_old = Lti::Asset.create!(submission: hw, submission_attempt: 99)
  users = students + [inactive, staff]
  [course, Account.default, *users].each { |x| Lti::V1p1::Asset.opaque_identifier_for(x) }
  group = course.groups.create!(name: "Study group")
  students.take(2).each { |user| group.add_user(user) }
  group.update!(leader: students.first)
  h = { group: group.id, group_ctx: Lti::V1p1::Asset.opaque_identifier_for(group),
        rl: a.line_items.first.resource_link.resource_link_uuid, course: course.id, ctx: course.reload.lti_context_id, tool: pub.deployments.first.id, anon_tool: anon.deployments.first.id,
        tok: mint.call(pub.developer_key, [nrps]), anon: mint.call(anon.developer_key, [nrps]),
        ags: mint.call(pub.developer_key, ["https://purl.imsglobal.org/spec/lti-ags/scope/lineitem"]),
        expired: mint.call(pub.developer_key, [nrps], iat: now - 7200, exp: now - 3600),
        acct: mint.call(other.developer_key, [nrps]), past: "past-#{side}-#{tag}" }
  users.each { |u| u.update_root_account_ids; u.save! }
  users.each_with_index do |u, i|
    h[:"u#{i}"] = u.id
    h[:"lti#{i}"] = u.reload.lti_id
    h[:"opq#{i}"] = u.lti_context_id
  end
  t_anon.update_column(:domain, "")
  h.merge!(deployment: mint.call(anon.developer_key, [deployment]), future: mint.call(pub.developer_key, [nrps], nbf: now + 3600),
           a: a.id, b: b.id, plain: plain.id, p_run: p_run.id, p_done: p_done.id, p_anon: p_anon.id, p_plain: p_plain.id,
          p_course: p_course.id, prog: mint.call(pub.developer_key, [prog]), pns: mint.call(pub.developer_key, [pns]),
          pns_anon: mint.call(anon.developer_key, [pns]), pns_acct: mint.call(other.developer_key, [pns]),
          pns_expired: mint.call(pub.developer_key, [pns], iat: now - 7200, exp: now - 3600), dk: pub.developer_key.global_id,
          acctx: Account.default.reload.lti_context_id, eula: mint.call(pub.developer_key, [eula]),
          eula_anon: mint.call(anon.developer_key, [eula]), look: mint.call(pub.developer_key, [look, ffs]),
          look_acct: mint.call(other.developer_key, [look, ffs]), ds: mint.call(pub.developer_key, ds), aet: mint.call(pub.developer_key, aet), apr: mint.call(pub.developer_key, apr), apr_anon: mint.call(anon.developer_key, apr),
          ap: ap.id, ap_anon: ap_anon.id, asset: asset.uuid, asset_b: asset_b.uuid, asset_old: asset_old.uuid, other_root: other.account_id, other_uuid: Account.find(other.account_id).uuid, root: Account.default.id,
          sub: Account.default.sub_accounts.create!(name: "NRPS sub #{tag}", default_time_zone: "Eastern Time (US & Canada)").id,
          ff_row: FeatureFlag.where(context: Account.default, feature: "lti_asset_processor").first&.id)
  h[:sub_uuid] = Account.find(h[:sub]).uuid
  jwk_scope = TokenScopes::LTI_UPDATE_PUBLIC_JWK_SCOPE
  plain_dk = DeveloperKey.create!(name: "JWK plain", scopes: [], is_lti_key: false)
  [plain_dk, pub.developer_key].each { |k| k.update_columns(created_at: fixed, updated_at: fixed) }
  h.merge!(dk_plain: plain_dk.global_id, dk_plain_key: plain_dk.api_key, dk_key: pub.developer_key.api_key,
           asset_id: asset.id, asset_b_id: asset_b.id, asset_old_id: asset_old.id, dk_reg: pub.id)
  h.merge!(jwk: mint.call(pub.developer_key, [jwk_scope]), jwk_plain: mint.call(plain_dk, [jwk_scope]),
           jwk_anon: mint.call(anon.developer_key, [nrps]))
  out[side] = h
end
puts JSON.generate(out)
