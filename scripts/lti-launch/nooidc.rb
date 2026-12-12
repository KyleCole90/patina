# SEED_EXTRA for the `nooidc` set: a 1.3 key without an
# oidc_initiation_url, so the login form posts to the tool's launch_url
nokey = DeveloperKey.new(account: root, name: "No OIDC", redirect_uris: ["https://nooidc.example.com/launch"],
                         scopes: [], is_lti_key: true)
nokey.generate_rsa_keypair!
nokey.save!
nokey.developer_key_account_bindings.first.update!(workflow_state: "on")
noreg = Lti::Registration.create!(name: nokey.name, account: root, vendor: "Test", workflow_state: "on",
                                  admin_nickname: nokey.name, created_by: User.first, updated_by: User.first)
nokey.update!(lti_registration: noreg)
notool = tool13(course, nokey, "No OIDC", "public", {
                  "target_link_uri" => "https://nooidc.example.com/top",
                  "course_navigation" => { "text" => "NoOIDC Nav", "target_link_uri" => "https://nooidc.example.com/nav" },
                  "link_selection" => { "text" => "NoOIDC Link", "url" => "https://nooidc.example.com/linkurl" },
                  "editor_button" => { "text" => "NoOIDC Ed", "message_type" => "LtiDeepLinkingRequest",
                                       "icon_url" => "https://nooidc.example.com/i.png" }
                })
notool.update!(url: "https://nooidc.example.com/launch", domain: "nooidc.example.com")
noasg = course.assignments.create!(title: "No OIDC Asg", submission_types: "external_tool", workflow_state: "published", points_possible: 10,
                                   external_tool_tag_attributes: { content: notool, url: "https://nooidc.example.com/asg" })
noitem = mod.add_item(type: "context_external_tool", id: notool.id, url: "https://nooidc.example.com/item", title: "NoOIDC Item")
noitem.publish!
[course, root, sub].each { |c| c.update_columns(lti_context_id: nil) }
Delayed::Job.delete_all
puts JSON.generate(
  root: root.id, sub: sub.id, course: course.id, ctool: ctool.id, atool: atool.id, rtool: rtool.id, etool: etool.id, htool: htool.id, badtool: badtool.id, domtool: domtool.id,
  item_link: item_link.id, item_bare: item_bare.id, rl: rl.id,
  admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, obs_p: obs_p.id, outsider_p: outsider_p.id,
  s1_id: s1.id, teacher_id: teacher.id, admin_id: admin.id, key1: key1.global_id, **hints,
  notool: notool.id, noasg: noasg.id, noitem: noitem.id
)
