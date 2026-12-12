# Gate 1 fixtures for lti-reg-writes (wave 19), one set per server so writes
# on one side never touch the other's rows. Each set has a root account with
# templates off (`root`) and one with templates on (`troot`), an admin and a
# teacher with API tokens, manual registrations, a Dynamic Registration and
# Site Admin templates. Rows Site Admin owns are shared by both sets.
require "json"
tag = SecureRandom.hex(4)
default = Account.default
token = ->(u) { u.access_tokens.create!(purpose: "lti-reg-writes gate 1").tap(&:used!).full_token }
person = lambda do |name|
  u = User.create!(name:)
  u.pseudonyms.create!(unique_id: "#{name.downcase.tr(" ", "_")}_#{tag}_#{SecureRandom.hex(3)}@example.com", account: default, password: "asdfasdf1", password_confirmation: "asdfasdf1")
  u
end
%w[lti_tool_configurations lti_registrations lti_context_controls lti_overlays lti_overlay_versions lti_registration_history_entries
   lti_registration_account_bindings lti_ims_registrations lti_registration_update_requests error_reports
   developer_keys developer_key_account_bindings lti_tool_proxies lti_product_families].each_with_index do |t, i|
  # each table in its own id range, so a new row's id never equals another table's fixture id
  seq = ActiveRecord::Base.connection.select_value("SELECT pg_get_serial_sequence('public.#{t}', 'id')")
  ActiveRecord::Base.connection.execute("SELECT setval('#{seq}', GREATEST(nextval('#{seq}'), #{(i + 1) * 100_000}))")
end
# a spec run can leave Site Admin and the default key recreated under new
# ids: drop the cached ones, and keep the default key on for the tokens
Account.clear_special_account_cache!(force: true)
DeveloperKey.instance_variable_set(:@special_keys, {})
sa = Account.site_admin
DeveloperKeyAccountBinding.find_or_create_by!(developer_key: DeveloperKey.default, account: sa) { |b| b.workflow_state = "on" }.update!(workflow_state: "on")
sa_admin = User.find_by(name: "LRW Site Admin") || person.call("LRW Site Admin").tap { |u| sa.account_users.create!(user: u) }
config = lambda do |title, domain|
  { title:, description: "LRW", target_link_uri: "https://#{domain}/launch",
    oidc_initiation_url: "https://#{domain}/login", public_jwk_url: "https://#{domain}/jwks",
    redirect_uris: ["https://#{domain}/launch"], scopes: ["https://purl.imsglobal.org/spec/lti-ags/scope/lineitem"],
    domain:, privacy_level: "public", custom_fields: { "a" => "b" },
    launch_settings: { text: title, icon_url: "https://#{domain}/icon.png" },
    placements: [{ placement: "course_navigation", message_type: "LtiResourceLinkRequest", text: "Nav" },
                 { placement: "account_navigation", message_type: "LtiResourceLinkRequest" }] }
end
create = lambda do |account, user, name, domain, **extra|
  Lti::CreateRegistrationService.call(account:, created_by: user,
                                      registration_params: { name:, admin_nickname: "#{name} nick", vendor: "LRW Vendor", description: "d" }.merge(extra),
                                      configuration_params: config.call(name, domain), overlay_params: {})
end
# Site Admin templates (shared): one forced on, one allowed, one off
sa_regs = Lti::Registration.where(account: sa, name: ["LRW SA on", "LRW SA allow", "LRW SA off"]).active.index_by(&:name)
sa_regs["LRW SA on"] ||= create.call(sa, sa_admin, "LRW SA on", "dup.lrw.example.com")
sa_regs["LRW SA allow"] ||= create.call(sa, sa_admin, "LRW SA allow", "dup.lrw.example.com")
sa_regs["LRW SA off"] ||= create.call(sa, sa_admin, "LRW SA off", "sa-off.lrw.example.com")
sa_regs.each_value { |r| r.manual_configuration.update_column(:domain, "dup.lrw.example.com") }
Lti::AccountBindingService.call(account: sa, user: sa_admin, registration: sa_regs["LRW SA allow"], workflow_state: :allow)
Lti::AccountBindingService.call(account: sa, user: sa_admin, registration: sa_regs["LRW SA off"], workflow_state: :off)
Lti::AccountBindingService.call(account: sa, user: sa_admin, registration: sa_regs["LRW SA on"], workflow_state: ENV["SA_ON"] == "1" ? :on : :allow)
# a Site Admin registration last updated by someone without Site Admin
# rights still shows "Instructure"
plain = User.find_by(name: "LRW Plain") || person.call("LRW Plain")
sa_regs["LRW SA allow"].update_column(:updated_by_id, plain.id)
Lti::Overlay.find_or_create_by!(registration: sa_regs["LRW SA on"], account: sa) do |o|
  o.data = { title: "LRW SA ov", description: "sa overlay" }
  o.updated_by = sa_admin
end
out = { shard: Shard.default.id, sa: sa.id, sa_on: sa_regs["LRW SA on"].id, sa_allow: sa_regs["LRW SA allow"].id, sa_off: sa_regs["LRW SA off"].id,
        sa_allow_key: sa_regs["LRW SA allow"].developer_key.global_id }
%w[rails rust].each do |side|
  root = Account.create!(name: "LRW root #{tag}")
  troot = Account.create!(name: "LRW troot #{tag}")
  root.disable_feature!(:lti_registrations_templates)
  troot.enable_feature!(:lti_registrations_templates)
  [root, troot].each { |a| a.enable_feature!(:lti_registrations_next) } if ENV["NEXT"] == "1"
  [root, troot].each { |a| a.enable_feature!(:lti_deactivate_registrations) }
  [root, troot].each { |a| a.enable_feature!(:lti_registrations_history) }
  sub = root.sub_accounts.create!(name: "LRW sub")
  subsub = sub.sub_accounts.create!(name: "LRW subsub")
  sub2 = root.sub_accounts.create!(name: "LRW sub2")
  other_sub = troot.sub_accounts.create!(name: "LRW other sub")
  sub3 = root.sub_accounts.create!(name: "LRW sub3")
  sub3_course = sub3.courses.create!(name: "LRW sub3 course", workflow_state: "available")
  sub4 = root.sub_accounts.create!(name: "LRW sub4")
  sub4_course = sub4.courses.create!(name: "LRW sub4 course", workflow_state: "available")
  course = root.courses.create!(name: "LRW course", workflow_state: "available")
  sub_course = sub.courses.create!(name: "LRW sub course", workflow_state: "available")
  subsub_course = subsub.courses.create!(name: "LRW subsub course", workflow_state: "available")
  admin = person.call("LRW Admin")
  root.account_users.create!(user: admin)
  troot.account_users.create!(user: admin)
  teacher = person.call("LRW Teacher")
  course.enroll_teacher(teacher, enrollment_state: "active")
  reg = create.call(root, admin, "LRW reg", "dup.lrw.example.com")
  reg2 = create.call(root, admin, "LRW reg2", "Other.LRW.example.com")
  treg = create.call(troot, admin, "LRW treg", "dup.lrw.example.com")
  dk = DeveloperKey.create!(account: root, is_lti_key: true, public_jwk_url: "https://ims.lrw.example.com/jwks", name: "LRW ims",
                            redirect_uris: ["https://ims.lrw.example.com/launch"], scopes: [])
  ims = Lti::IMS::Registration.create!(developer_key: dk, lti_registration: dk.lti_registration, guid: SecureRandom.uuid,
                                       client_name: "LRW ims", jwks_uri: "https://ims.lrw.example.com/jwks",
                                       initiate_login_uri: "https://ims.lrw.example.com/login",
                                       redirect_uris: ["https://ims.lrw.example.com/launch"], scopes: [],
                                       lti_tool_configuration: { claims: [], domain: "DUP.lrw.example.com", messages: [],
                                                                 target_link_uri: "https://ims.lrw.example.com/launch",
                                                                 "https://canvas.instructure.com/lti/privacy_level": "public" })
  if ENV["NEXT"] == "1"
    del_ctl = Lti::ContextControlService.create_or_update({ account_id: sub2.id, deployment_id: reg.deployments.first.id, registration_id: reg.id,
                                                            available: true, workflow_state: :active, created_by: admin, updated_by: admin })
    del_ctl.destroy
    ov = Lti::Overlay.create!(registration: reg, account: root, updated_by: admin, data: { title: "LRW ov", description: "first" })
    ov.update!(data: { title: "LRW ov2", description: "second", privacy_level: "public" }, updated_by: admin)
    ov.update!(data: { title: "LRW ov3", privacy_level: "public" }, updated_by: teacher)
  end
  # update requests: a pending Dynamic Registration one, then an older
  # accepted manual one
  ims_ur = Lti::RegistrationUpdateRequest.create!(root_account: root, lti_registration: ims.lti_registration, created_by: admin, updated_by: teacher,
                                                  uuid: SecureRandom.uuid, comment: "ims ur",
                                                  lti_ims_registration: { client_name: "LRW ims v2", jwks_uri: "https://ims.lrw.example.com/jwks2",
                                                                          initiate_login_uri: "https://ims.lrw.example.com/login2",
                                                                          redirect_uris: ["https://ims.lrw.example.com/launch"], scopes: [], logo_uri: "https://ims.lrw.example.com/logo.png",
                                                                          lti_tool_configuration: { claims: [], domain: "ims.lrw.example.com", target_link_uri: "https://ims.lrw.example.com/launch",
                                                                                                    "https://canvas.instructure.com/lti/tool_id": "lrw-ims",
                                                                                                    messages: [{ type: "LtiResourceLinkRequest", label: "Nav", placements: ["course_navigation"],
                                                                                                                 "https://canvas.instructure.com/lti/launch_width": "400" },
                                                                                                               { type: "LtiEulaRequest", target_link_uri: "https://ims.lrw.example.com/eula" }] } })
  manual_ur = Lti::RegistrationUpdateRequest.create!(root_account: root, lti_registration: reg, created_by: admin, accepted_at: Time.zone.now, created_at: 1.day.ago,
                                                     canvas_lti_configuration: { title: "LRW v2", target_link_uri: "https://x.lrw.example.com/launch",
                                                                                 extensions: [{ platform: "canvas.instructure.com", privacy_level: "anonymous",
                                                                                                settings: { text: "s", course_navigation: { text: "legacy" }, placements: [{ placement: "course_navigation" }] } },
                                                                                              { platform: "other.example.com", settings: {} }] })
  Lti::Overlay.create!(registration: sa_regs["LRW SA allow"], account: root, updated_by: admin, data: { title: "LRW root ov of SA allow" }) if ENV["INHERIT"] == "1"
  # root turns the allowed Site Admin template on for itself
  Lti::AccountBindingService.call(account: root, user: admin, registration: sa_regs["LRW SA allow"], workflow_state: :on) if ENV["INHERIT"] == "1"
  # local copies of the allowed Site Admin template, for unbind
  [root, troot].each { |a| Lti::InstallTemplateRegistrationService.call(account: a, user: admin, template: sa_regs["LRW SA allow"]) } if ENV["UNBIND"] == "1"
  b3_extra = {}
  if ENV["B3"] == "1"
    root.enable_feature!(:lti_dr_registrations_update)
    sa.account_users.create!(user: admin)
    root_host = "www.example.com"
    DeveloperKeyAccountBinding.find_or_create_by!(developer_key: dk, account: root).update!(workflow_state: "on")
    now_i = Time.zone.now.to_i
    adv_tok = lambda do |key, scs|
      JSON::JWT.new({
        iss: "https://canvas.instructure.com",
        sub: key.global_id,
        aud: "http://www.example.com/login/oauth2/token",
        iat: now_i,
        exp: now_i + 3600,
        nbf: now_i - 30,
        jti: SecureRandom.uuid,
        scopes: scs.join(" "),
      }).sign(Canvas::Security.jwt_encryption_keys.first, :HS256).to_s
    end
    dr_jwt = lambda do |claims, exp = nil|
      Canvas::Security.create_jwt(claims, exp || (Time.zone.now + 1.hour))
    end
    base_dr = {
      uuid: SecureRandom.uuid,
      initiated_at: Time.zone.now.iso8601,
      user_id: admin.global_id,
      root_account_global_id: root.global_id,
      root_account_domain: root_host,
      registration_url: "https://dr.example.com/register",
    }
    b3_extra = {
      root_host:,
      ims_guid: ims.guid,
      ims_ur_uuid: ims_ur.uuid,
      dr_tok: dr_jwt.call(base_dr),
      dr_tok_expired: dr_jwt.call(base_dr, Time.zone.now - 1.hour),
      dr_tok_bad_claims: dr_jwt.call({ user_id: admin.global_id }),
      dr_tok_other_user: dr_jwt.call(base_dr.merge(user_id: teacher.global_id)),
      dr_tok_other_acct: dr_jwt.call(base_dr.merge(root_account_global_id: troot.global_id)),
      adv_tok_rw: adv_tok.call(dk, [TokenScopes::LTI_REGISTRATION_SCOPE]),
      adv_tok_ro: adv_tok.call(dk, [TokenScopes::LTI_REGISTRATION_READ_ONLY_SCOPE]),
      adv_tok_other: adv_tok.call(reg2.developer_key, [TokenScopes::LTI_REGISTRATION_SCOPE]),
      adv_tok_noscope: adv_tok.call(dk, [TokenScopes::LTI_AGS_LINE_ITEM_SCOPE]),
    }
  end
  out[side] = { root: root.id, troot: troot.id, term: root.default_enrollment_term.id, tterm: troot.default_enrollment_term.id, sub: sub.id, course: course.id, admin: admin.id, teacher: teacher.id,
                sa_tok: token.call(sa_admin), admin_tok: token.call(admin), teacher_tok: token.call(teacher),
                subsub: subsub.id, other_sub: other_sub.id, sub3: sub3.id, sub3_course: sub3_course.id, sub4: sub4.id, sub4_course: sub4_course.id, sub2: sub2.id, sub_course: sub_course.id, subsub_course: subsub_course.id,
                tool: reg.deployments.first&.id, tool2: reg2.deployments.first&.id, ttool: treg.deployments.first&.id,
                reg: reg.id, reg2: reg2.id, dk: reg.developer_key&.id, dkab: reg.developer_key&.developer_key_account_bindings&.first&.id, dk2: reg2.developer_key&.id, tdk: treg.developer_key&.id, ov: Lti::Overlay.find_by(registration: reg, account: root)&.id, treg: treg.id, ims_reg: ims.lti_registration_id, ims: ims.id, ims_dk: dk.id, ims_ur: ims_ur.id, manual_ur: manual_ur.id }.merge(b3_extra)
  if ENV["IMS_CASES"] == "1"
    family = Lti::ProductFamily.create!(vendor_code: "lrw-#{root.id}", product_code: "lrw", root_account: root, vendor_name: "LRW")
    service = { "service" => "tcp#ToolProxy.collection", "action" => ["POST"] }
    raw = { "@id" => "https://lrw.example.com/tool", "security_contract" => { "tool_service" => [service] } }
    proxy = Lti::ToolProxy.create!(shared_secret: "shared_secret", guid: SecureRandom.uuid, product_version: "1", lti_version: "LTI-2p0",
                                  workflow_state: "active", raw_data: raw, name: "LRW", context: root, product_family: family)
    access = Lti::OAuth2::AccessToken.create_jwt(aud: ["www.example.com"], sub: proxy.guid).to_s
    out[side].merge!(proxy: proxy.id, proxy_family: family.id, proxy_guid: proxy.guid, proxy_tok: access)
  end
end
puts JSON.generate(out)
