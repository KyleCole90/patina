# frozen_string_literal: true

# Gate 1 seed for w24 lti-quizzes-pages (slot 4): quiz blank names Onigmo
# reads as regexp syntax, a quiz destroy in a paced course, 1.1 tools that
# tie in Rails' tool ORDER BY, and a developer key whose stored URLs
# validates_as_url rewrites.
require "json"
root = Account.default
tag = SecureRandom.hex(3)
now = Time.utc(2026, 5, 4, 12).to_i
mk = lambda do |n|
  u = User.create!(name: "w24 #{n}", short_name: "w24 #{n}", sortable_name: "#{n}, w24", workflow_state: "registered")
  p = u.pseudonyms.create!(unique_id: "w24lqp#{n}#{tag}@example.com", account: root)
  [u, p]
end
admin, admin_p = mk.("admin")
root.account_users.create!(user: admin)
t, tp = mk.("teacher")
s, sp = mk.("student")
mkc = lambda do |name|
  c = Course.create!(name:, account: root, workflow_state: "available")
  c.enroll_teacher(t, enrollment_state: "active")
  c.enroll_student(s, enrollment_state: "active")
  c
end
out = { root: root.id, admin_p: admin_p.id, t_p: tp.id, s_p: sp.id }

# quiz blanks
qc = mkc.("w24 blanks")
blanks = lambda do |title, names, type = "fill_in_multiple_blanks_question"|
  q = qc.quizzes.create!(title:, quiz_type: "assignment", shuffle_answers: false)
  text = "<p>" + names.map { |n| "[#{n}]" }.join(" and ") + "</p>"
  answers = names.each_with_index.map { |n, i| { id: 300 + i, text: "ans#{i}", blank_id: n, weight: 100 } }
  q.quiz_questions.create!(position: 1, question_data: { question_name: "B", question_type: type, question_text: text,
                                                         points_possible: 2.0, answers: })
  q.generate_quiz_data
  q.publish!
  q
end
out[:qc] = qc.id
out[:fib] = blanks.("fib", ["a.b", "c\\hd", "^e", "x{2}"]).id
out[:dd] = blanks.("dropdowns", ["(?=q)q", "w\\h"], "multiple_dropdowns_question").id
out[:bad] = blanks.("bad", ["a[", "ok"]).id

# quiz destroy in a paced course
pc = mkc.("w24 paced")
pc.update!(enable_course_paces: true)
mod = pc.context_modules.create!(name: "w24 paced module")
pq = pc.quizzes.create!(title: "paced quiz", quiz_type: "assignment")
pq.quiz_questions.create!(position: 1, question_data: { question_name: "MC", question_type: "multiple_choice_question",
                                                        question_text: "<p>Pick</p>", points_possible: 2.0,
                                                        answers: [{ id: 101, text: "A", weight: 100 }] })
pq.generate_quiz_data
pq.publish!
mod.add_item(type: "quiz", id: pq.id)
pace = pc.course_paces.create!(workflow_state: "active")
pace.publish
pace.course_pace_module_items.each { |i| i.update!(duration: 2) }
pq.assignment.assignment_overrides.create!(set_type: "ADHOC", due_at: 3.days.from_now, due_at_overridden: true, title: "pace").tap do |o|
  o.assignment_override_students.create!(user: s)
end
out[:pc] = pc.id
out[:pq] = pq.id

# 1.1 tools that tie: same context, version, duplicate state and precedence
mint = lambda do |dk, scopes|
  Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: dk.global_id, aud: "http://www.example.com/login/oauth2/token",
                                iat: now, exp: now + 3600, jti: SecureRandom.uuid, scopes: scopes.join(" ") })
end
all = TokenScopes::LTI_AGS_SCOPES + ["https://canvas.instructure.com/lti/public_jwk/scope/update"]
config = { title: "w24 tool", description: "w24", target_link_uri: "https://tie.example/launch",
           oidc_initiation_url: "https://tie.example/login", public_jwk_url: "https://tie.example/jwks",
           redirect_uris: ["https://tie.example/launch"], scopes: all, domain: "tie.example", privacy_level: "public",
           launch_settings: { text: "w24" }, placements: [{ placement: "link_selection", message_type: "LtiResourceLinkRequest" }] }
reg = Lti::CreateRegistrationService.call(account: root, created_by: admin, registration_params: { name: "w24 #{tag}" },
                                          configuration_params: config, overlay_params: {},
                                          developer_key_params: { is_lti_key: true, public_jwk_url: "https://tie.example/jwks", name: "w24 #{tag}", scopes: all })
reg.deployments.first.context_controls.first.update!(available: true)
Lti::AccountBindingService.call(account: root, registration: reg, user: admin, workflow_state: :on)
reg.update_column(:lock_deploying, false)
dk = reg.developer_key
tc = mkc.("w24 ties")
legacy = (1..3).map do |i|
  tc.context_external_tools.create!(name: "tie #{i}", url: "https://tie.example/launch", consumer_key: "k#{i}", shared_secret: "s")
end
ExternalToolCollaboration.create!(context: tc, user_id: admin.id, collaboration_type: "Example", title: "Shared",
                                  document_id: "tie-1", url: "https://tie.example/launch")
dom = mkc.("w24 domain ties")
dom_legacy = (1..2).map { |i| dom.context_external_tools.create!(name: "dom #{i}", domain: "tie.example", consumer_key: "d#{i}", shared_secret: "s") }
ExternalToolCollaboration.create!(context: dom, user_id: admin.id, collaboration_type: "Example", title: "Shared",
                                  document_id: "tie-2", url: "https://tie.example/other")
out.merge!(tc: tc.id, dom: dom.id, dk: dk.global_id, tok: mint.(dk, all), legacy: legacy.map(&:id))
# line items over 1.1 tools the 1.3 tool doesn't match
lc = mkc.("w24 line item ties")
lc_legacy = (1..3).map do |i|
  lc.context_external_tools.create!(name: "li tie #{i}", url: "https://tie.example/legacy", consumer_key: "l#{i}", shared_secret: "s")
end
reg.new_external_tool(lc, current_user: admin)
# an assignment on the 1.3 tool whose line items and links are gone
mig = lc.assignments.create!(title: "w24 migrate", points_possible: 10, submission_types: "external_tool",
                             external_tool_tag_attributes: { url: "https://tie.example/launch", content: ContextExternalTool.find_by!(developer_key: dk, context: root) })
mig.grade_student(s, grade: 7, grader: t)
Lti::Result.where(lti_line_item_id: Lti::LineItem.where(assignment: mig).select(:id)).delete_all
Lti::LineItem.where(assignment: mig).delete_all
Lti::ResourceLink.where(context: mig).delete_all
out[:mig_uuid] = mig.lti_context_id
out.merge!(lc: lc.id, lc_legacy: lc_legacy.map(&:id))
# the statement whose first match `from_url` returns when the
# `.not_duplicate` match is a 1.1 tool: the whole relation (ids only)
rel = lambda do |ctx, prefer_1_1|
  r = Lti::ToolFinder.send(:potential_matching_tools, context: ctx, prefer_1_1:).active
  Lti::ToolFinderUtils.filter_by_unavailable_context_controls(r, ctx).to_sql
    .sub('SELECT "context_external_tools".*', 'SELECT "context_external_tools".id')
end
out.merge!(lc_sql: rel.(lc, false), tc_sql: rel.(tc, true), dom_sql: rel.(dom, true), dom_legacy: dom_legacy.map(&:id))

# 1.1 assignments and module items a client-id install migrates
uc = mkc.("w24 upgrade")
old = uc.context_external_tools.create!(name: "up legacy", url: "https://tie.example/launch", consumer_key: "u", shared_secret: "s")
direct = uc.assignments.create!(title: "w24 up direct", points_possible: 5, submission_types: "external_tool",
                                external_tool_tag_attributes: { url: "https://tie.example/launch", content: old })
direct.grade_student(s, grade: 4, grader: t)
indirect = uc.assignments.create!(title: "w24 up indirect", points_possible: 5, submission_types: "external_tool",
                                  external_tool_tag_attributes: { url: "https://tie.example/launch?i=1", content: old })
indirect.external_tool_tag.update_column(:content_id, nil)
mod = uc.context_modules.create!(name: "w24 up module")
mod.add_item(type: "context_external_tool", id: old.id, url: "https://tie.example/launch?m=1", title: "w24 up item")
loose = mod.add_item(type: "context_external_tool", id: old.id, url: "https://tie.example/launch?m=2", title: "w24 up loose")
loose.update_columns(content_id: nil, title: nil, comments: "Comments")
bad = mod.add_item(type: "context_external_tool", id: old.id, url: "https://tie.example/launch?m=3", title: "w24 up bad")
bad.update_column(:url, "https://tie.example/launch?m=3 x")
# from_url bound these to the account's 1.3 tool: point them back at the
# 1.1 tool, without the 1.3 links and line items that binding made
Lti::Result.where(lti_line_item_id: Lti::LineItem.where(assignment: [direct, indirect]).select(:id)).delete_all
Lti::LineItem.where(assignment: [direct, indirect]).delete_all
Lti::ResourceLink.where(context: [direct, indirect]).delete_all
links = ContentTag.where(context: uc, associated_asset_type: "Lti::ResourceLink").pluck(:associated_asset_id)
ContentTag.where(context: uc).update_all(associated_asset_type: nil, associated_asset_id: nil)
Lti::ResourceLink.where(id: links).delete_all
ContentTag.where(id: [direct.external_tool_tag.id] + mod.content_tags.where.not(id: loose.id).pluck(:id)).update_all(content_id: old.id)
direct.grade_student(s, grade: 3, grader: t) if direct.submissions.where(user: s).where.not(score: nil).none?
out[:uc] = uc.id

# developer key URLs saved before validates_as_url
jk = DeveloperKey.new(account: nil, is_lti_key: true, name: "w24 jwk #{tag}", scopes: all, redirect_uris: ["https://jwk.example/launch"])
jk.generate_rsa_keypair!
jk.save!
jk.developer_key_account_bindings.first&.update!(workflow_state: "on")
jk.update_columns(oidc_initiation_url: "jwk.example/login", public_jwk_url: nil)
out[:jk_tok] = mint.(jk, all)
out[:jwk] = jk.public_jwk
# an LTI 2 tool proxy re-registering in a course
rc = mkc.("w24 rereg")
family = Lti::ProductFamily.create!(vendor_code: "w24-#{tag}", product_code: "w24", root_account: root, vendor_name: "W24")
raw = { "@id" => "https://w24.example.com/tool", "security_contract" => { "tool_service" => [{ "service" => "tcp#ToolProxy.collection", "action" => ["POST"] }] } }
proxy = Lti::ToolProxy.create!(shared_secret: "shared_secret", guid: SecureRandom.uuid, product_version: "1", lti_version: "LTI-2p0",
                               workflow_state: "active", raw_data: raw, name: "W24", context: rc, product_family: family)
access = Timecop.freeze(Time.utc(2026, 5, 4, 11, 59)) { Lti::OAuth2::AccessToken.create_jwt(aud: ["www.example.com"], sub: proxy.guid).to_s }
out.merge!(rc: rc.id, proxy: proxy.id, proxy_tok: access)
# tool names the old ICU table didn't cover, for the launch definitions order
ld = mkc.("w24 launch names")
["Ωmega", "ǅemo", "𝒜script", "🙂 smile", "한국어", "ﬀ lig", "Äpfel", "aardvark"].each_with_index do |n, i|
  ld.context_external_tools.create!(name: n, url: "https://names.example/#{i}", consumer_key: "n#{i}", shared_secret: "s",
                                    course_navigation: { enabled: true })
end
out[:ld] = ld.id
puts JSON.generate(out)
