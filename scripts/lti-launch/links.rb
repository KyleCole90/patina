# frozen_string_literal: true

rich = Lti::ResourceLink.create_with(course, ctool, { "rich" => "text" }, ctool.url)
asg = course.assignments.create!(title: "Linked", points_possible: 10, submission_types: "none")
assignment_rl = Lti::ResourceLink.create_with(asg, ctool, nil, ctool.url)
line = rich.line_items.create!(assignment: asg, label: "Line", score_maximum: 10, client_id: key1.global_id)
line.results.create!(user: s1, result_score: 4, result_maximum: 10, created_at: Time.now.utc, updated_at: Time.now.utc)
other = rich.line_items.create!(assignment: asg, label: "Other", score_maximum: 10, client_id: key1.global_id)
other.destroy!

# Signed hints with incomplete claims still go through the normal OIDC checks.
extra_hints = {
  no_verifier: { context_type: "Course", context_id: course.id },
  no_context: { context_type: "Course", verifier: "nope" },
  text_context: { context_type: "Course", context_id: course.global_id.to_s, verifier: "nope" },
  no_type: { context_id: course.id, verifier: "nope" },
  bad_type: { context_type: "MissingContext", context_id: course.id, verifier: "nope" },
  parent: { context_type: "Course", context_id: course.id, verifier: "nope", parent_frame_context: "bad" },
  other_shard: { context_type: "Course", context_id: course.id, verifier: "nope", parent_frame_context: "9876000000000001" }
}.transform_values { |claims| Canvas::Security.create_jwt(claims, exp) }
good = tool11.call(course, "Valid URL 11", "https://one.example.com/launch", "one.example.com")

token = teacher.access_tokens.create!(purpose: "Sessionless LTI gate").tap(&:used!).full_token
assessment = course.assignments.create!(title: "Assessment", submission_types: "external_tool", workflow_state: "published",
                                        points_possible: 10, external_tool_tag_attributes: { content: ctool, url: ctool.url })
size = tool13(course, key1, "Sizes", "public", { "course_navigation" => { "text" => "Size" } })
size.update_columns(settings: { course_navigation: { text: "Size", selection_height: "-42px", selection_width: "auto" },
                                custom_fields: { "float" => 3.25 },
                                message_settings: [{ type: "LtiEulaRequest", enabled: true,
                                                     custom_fields: { yn: true, ary: ["x"], obj: { foo: "bar" } } }] })
now = Time.utc(2026, 5, 4, 12).to_i
jwk = Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: key1.global_id,
                                    aud: "http://www.example.com/login/oauth2/token", iat: now, exp: now + 3600,
                                    jti: SecureRandom.uuid, scopes: TokenScopes::LTI_UPDATE_PUBLIC_JWK_SCOPE })
weird = { region: { oidc_initiation_urls: "bad" }, broken: { custom_fields: "bad" },
          unknown: { custom_fields: { variable: "$Unregistered.foo", sub: "a ${Unregistered.foo}" } } }.map do |name, settings|
  tool = tool13(course, key1, name.to_s, "public", { "course_navigation" => { "text" => name.to_s } })
  tool.update_columns(settings: { course_navigation: { text: name.to_s } }.merge(settings))
  [name, tool.id]
end.to_h
selection_data = Canvas::Security.create_jwt({ default_launch_url: "https://one.example.com/launch" }, exp)
item_data = Canvas::Security.create_jwt({ content_item_id: "db", oauth_consumer_key: "k11" }, exp)
item_path = "/courses/#{course.id}/external_content/success/external_tool_dialog/db"
signed_item = IMS::LTI::Services::MessageAuthenticator.new(
  "http://www.example.com#{item_path}",
  { "oauth_consumer_key" => "k11", "oauth_timestamp" => now.to_s, "oauth_nonce" => "test-return",
    "oauth_signature_method" => "HMAC-SHA1", "oauth_version" => "1.0", "lti_version" => "LTI-1p0",
    "return_type" => "url", "url" => "https://x", "data" => item_data }, "s11"
).signed_params
discussion = course.assignments.create!(title: "Report", submission_types: "discussion_topic", workflow_state: "published", points_possible: 5)
topic = course.discussion_topics.create!(title: "Report topic", assignment: discussion)
entry = topic.discussion_entries.create!(message: "Response", user: s1)
submission = discussion.submission_for_student(s1)
submission.save! if submission.new_record?
processor = Lti::AssetProcessor.create!(assignment: discussion, context_external_tool: ctool,
                                        title: "Review", url: "https://tool13.example.com/settings")
asset = Lti::Asset.find_or_create_by!(submission:, discussion_entry_version: entry.discussion_entry_versions.first!)
review = Lti::AssetReport.create!(asset:, asset_processor: processor, processing_progress: "Processed",
                                 report_type: "originality", title: "Review", result: "5%", priority: 1, timestamp: Time.at(now))
# Only the native-quiz sessionless branch needs this course navigation flag.
quiz_course = sub.courses.create!(name: "Quizzes", workflow_state: "available")
quiz_course.enroll_teacher(teacher, enrollment_state: "active")
quiz_assignment = quiz_course.assignments.create!(title: "Native quiz", workflow_state: "published")
quiz = tool11.call(quiz_course, "Quiz", "https://quiz.example.com/play", nil)
quiz.update_columns(tool_id: "Quizzes 2")
quiz_course.enable_feature!(:new_quizzes_native_experience)
odd = { numeric: { message_settings: [{ type: "LtiEulaRequest", enabled: true, target_link_uri: 420 }] },
        wrong: { course_navigation: { message_type: "Other" } },
        missing: {}, keyless: {} }.map do |name, settings|
  tool = tool13(course, key1, name.to_s, "public", { "course_navigation" => { "text" => name.to_s } })
  tool.update_columns(settings: { course_navigation: { text: name.to_s } }.merge(settings))
  tool.update_columns(developer_key_id: nil) if name == :keyless
  tool.update_columns(url: nil) if name == :missing
  [name, tool.id]
end.to_h
old_processor = Lti::AssetProcessor.create!(assignment: discussion, context_external_tool: ctool,
                                            title: "Old Review", url: "https://one.example.com/settings")
old_processor.update_columns(context_external_tool_id: good.id)
jwk_tokens = { invalid_flags: { auto_expire_tokens: true, force_token_reuse: true,
                                authorized_flows: %w[service_user_client_credentials service_user_client_credentials] },
               normalize: { icon_url: " ", public_jwk_url: " ", scopes: ags + ags } }.map do |name, attrs|
  dk = lti13_key(root, ags)
  dk.update_columns(attrs)
  [name, Canvas::Security.create_jwt({ iss: Canvas::Security.config["lti_iss"], sub: dk.global_id,
                                     aud: "http://www.example.com/login/oauth2/token", iat: now, exp: now + 3600,
                                     jti: SecureRandom.uuid, scopes: TokenScopes::LTI_UPDATE_PUBLIC_JWK_SCOPE })]
end.to_h
item_jwt = JSON::JWT.new({ aud: "http://www.example.com#{item_path}#dialog",
                           "org.imsglobal.lti.message" => { custom: {}, ext: {} } }).sign("s11", :HS256).to_s
group = course.groups.create!(name: "DL group")
group.add_user(s1)
dl_key = lti13_key(root, [])
rsa_key = OpenSSL::PKey::RSA.generate(2048)
dl_key.update!(public_jwk: JSON::JWK.new(rsa_key.public_key).merge("alg" => "RS256", "use" => "sig"))
tool13(root, dl_key, "Deep links", "public", { "editor_button" => { "text" => "Deep links" } })
dl_items = [{ type: "ltiResourceLink", title: "One Link", url: ctool.url,
              custom: { int: 2, bool: false, nothing: nil, array: [1], hash: { k: 1 } } },
            { type: "ltiResourceLink", title: "Two", url: ctool.url, custom: '{"label":"abc"}' }]
dl_sign = lambda do |items|
  JSON::JWT.new({
    iss: dl_key.global_id.to_s, aud: Canvas::Security.config["lti_iss"], iat: now, exp: now + 300, nonce: SecureRandom.uuid,
    "https://purl.imsglobal.org/spec/lti/claim/message_type" => "LtiDeepLinkingResponse",
    "https://purl.imsglobal.org/spec/lti/claim/version" => "1.3.0",
    "https://purl.imsglobal.org/spec/lti-dl/claim/content_items" => items
  }).sign(rsa_key, :RS256).to_s
end
dl = {
  group: group.id, dl_jwt: dl_sign.call(dl_items), dl_empty: dl_sign.call([]),
  dl_editor: Lti::DeepLinkingData.jwt_from(placement: "editor_button"),
  dl_asg: Lti::DeepLinkingData.jwt_from(placement: "assignment_selection"),
  dl_module: Lti::DeepLinkingData.jwt_from(placement: "module_index_menu_modal")
}
ci = { request_item: "ContentItemSelectionRequest", response_item: "ContentItemSelectionResponse",
       select_item: "ContentItemSelection" }.map do |name, message_type|
  tool = tool11.call(root, name.to_s, "https://#{name}.example.com/launch", nil)
  settings = %w[editor_button assignment_selection migration_selection resource_selection collaboration
                course_navigation account_navigation homework_submission].index_with do |_placement|
    { text: name.to_s, message_type: }
  end
  tool.update_columns(settings:)
  (settings.keys & Lti::ResourcePlacement::PLACEMENTS.map(&:to_s)).each do |placement_type|
    tool.context_external_tool_placements.find_or_create_by!(placement_type:)
  end
  [name, tool.id]
end.to_h
card13 = tool13(course, key1, "Card 13", "public", { "student_context_card" => { "text" => "Card" } })
card13.update_columns(domain: "card13.example.com", url: "https://card13.example.com/launch")
card11 = course.context_external_tools.create!(name: "Card 11", consumer_key: "c11", shared_secret: "secret",
                                             url: "https://card11.example.com/launch", privacy_level: "public",
                                             settings: { "student_context_card" => { "text" => "Card" } })
legacy_asg = course.assignments.create!(title: "Legacy launch", submission_types: "external_tool", workflow_state: "published",
                                        points_possible: 10, external_tool_tag_attributes: { content: good, url: good.url })
legacy_item = mod.add_item(type: "context_external_tool", id: good.id, url: good.url, title: "Legacy item")
legacy_item.publish!
cards = { card11: card11.id, card13: card13.id, s1_id: s1.id, legacy_asg: legacy_asg.id, legacy_item: legacy_item.id }
secure_asg = Canvas::Security.create_jwt({ lti_assignment_id: assessment.lti_context_id }, exp)
dl[:dl_assign] = Lti::DeepLinkingData.jwt_from(placement: "assignment_index_menu")
upgrade = course.assignments.create!(title: "Upgrade", submission_types: "external_tool", workflow_state: "published",
                                     points_possible: 20, external_tool_tag_attributes: { content: good, url: good.url })
upgrade.grade_student(s1, grade: "12", grader: teacher)
upgrade.external_tool_tag.update_columns(content_id: ctool.id, url: ctool.url)
upgrade_item = mod.add_item(type: "context_external_tool", id: good.id, url: good.url, title: "Upgrade module")
upgrade_item.publish!
upgrade_tool = tool13(course, key1, "Upgrade target", "public", {})
upgrade_tool.update_columns(url: "https://upgrade.example.com/launch", domain: "upgrade.example.com")
upgrade_item.update_columns(url: upgrade_tool.url, associated_asset_id: nil, associated_asset_type: nil)
dl[:dl_line] = dl_sign.call([{type: "ltiResourceLink", url: ctool.url, title: "Graded",
                              lineItem: {label: "Task", scoreMaximum: 25, resourceId: "R", tag: "T"}}])
dl[:dl_existing] = Lti::DeepLinkingData.jwt_from(placement: "module_menu_modal", context_module_id: mod.id)
dl[:dl_assignments_menu] = Lti::DeepLinkingData.jwt_from(placement: "course_assignments_menu")
dl[:dl_invalid] = dl_sign.call([{type: "ltiResourceLink", url: ctool.url, title: "Invalid", lineItem: {label: "No points"}}])
file = course.attachments.create!(filename: "launch.pdf", content_type: "application/pdf", size: 20)
file.update_columns(workflow_state: "available", file_state: "available")
cards[:export_file] = file.id
dl[:dl_link] = Lti::DeepLinkingData.jwt_from(placement: "link_selection")
cards.merge!(upgrade: upgrade.id, upgrade_item: upgrade_item.id, module_id: mod.id, secure_asg:, admin_p: admin_p.id)
variable_fields = Lti::VariableExpander.expansion_keys.reject do |key|
  key.match?(/logoutService|xapi|Caliper|PostMessageToken|service_jwt|<>|\.custom\.url/)
end.to_h { |k| ["var_#{k.gsub(/[^a-z0-9]/i, "_").downcase}", "$#{k}"] }
variable_fields["mixed"] = "x ${Canvas.assignment.id} y ${Canvas.account.name} z ${Canvas.course.sisSourceId}"
variable_fields["rights"] = "$Canvas.membership.permissions<read,read_as_admin,manage_grades,not_a_right>"
vars11 = tool11.call(root, "Variables 11", "https://vars11.example.com/launch", nil)
vars11.update_columns(settings: { "custom_fields" => variable_fields, "course_navigation" => { "text" => "Vars" } })
vars13 = tool13(root, key1, "Variables 13", "public", { "custom_fields" => variable_fields, "course_navigation" => { "text" => "Vars" },
                                                       "account_navigation" => { "text" => "Vars" } })
vars13.update_columns(url: "https://vars13.example.com/launch", domain: "vars13.example.com")
cards.merge!(vars11: vars11.id, vars13: vars13.id)
{ vars11_assignment: vars11, vars13_assignment: vars13 }.each do |name, tool|
  variable_assignment = course.assignments.create!(title: "Variables", submission_types: "external_tool", workflow_state: "published",
                                                  points_possible: 4, description: "Example", due_at: 3.days.from_now,
                                                  external_tool_tag_attributes: { content: tool, url: tool.url })
  cards[name] = variable_assignment.id
end
puts JSON.generate(**cards, **ci, **dl, item_jwt:, **jwk_tokens, **odd, old_processor: old_processor.id, resource_uuid: rich.resource_link_uuid, processor: processor.id, review: review.id, quiz: quiz.id, quiz_course: quiz_course.id, quiz_assignment: quiz_assignment.id, **weird, signed_item:, item_path:, selection_data:, teacher_id: teacher.id, atool: atool.id, etool: etool.id, jwk:, root: root.id, course: course.id, rich: rich.id, assignment_rl: assignment_rl.id, rl: rl.id,
                   teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id, key1: key1.global_id,
                   ctool: ctool.id, good: good.id, badtool: badtool.id, domtool: domtool.id, **hints, **extra_hints,
                   token:, size: size.id, assessment: assessment.id, item: item_link.id, lookup: rich.lookup_uuid)
