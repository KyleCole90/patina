root.settings[:enable_turnitin] = true
root.turnitin_account_id = "gate"
root.turnitin_shared_secret = "gate-secret"
root.turnitin_host = "api.turnitin.fake.test"
root.turnitin_comments = "School & college"
root.turnitin_pledge = "Author's own <work>"
root.save!
course.update!(turnitin_comments: "Course remarks")
plugin = PluginSetting.new(name: "vericite")
plugin.posted_settings = { host: "vericite.fake.test", account_id: "gate", shared_secret: "gate-key",
                           pledge: "It's mine!", comments: "VeriCite disclaimer" }
plugin.save!
family = Lti::ProductFamily.create!(vendor_code: "canvas_gate", product_code: "detection", vendor_name: "Gate", root_account: root)
raw = { "@type" => "ToolProxy", "lti_version" => "LTI-2p0", "tool_proxy_guid" => "similarity-gate",
        "tool_profile" => { "service_offered" => [{ "@id" => "urn:vnd.Canvas.Eula", "@type" => "RestServiceProfile",
          "endpoint" => "https://tool.example.com/eula", "action" => ["GET"] }] } }
proxy = Lti::ToolProxy.create!(context: course, guid: "similarity-gate", shared_secret: "gate-secret",
  product_family: family, product_version: "1", lti_version: "LTI-2p0", workflow_state: "active", raw_data: raw)
Lti::ToolProxyBinding.create!(tool_proxy: proxy, context: course, enabled: true)
resource = proxy.resources.create!(resource_type_code: "detector", name: "Detector")
handler = resource.message_handlers.create!(tool_proxy: proxy, message_type: "basic-lti-launch-request",
  launch_path: "https://tool.example.com/check", capabilities: ["Canvas.placements.similarityDetection"])
[course, a2c].each do |c|
  %w[turnitin vericite configured handler].each do |kind|
    a = c.assignments.create!(title: "Essay #{kind}", submission_types: "online_upload,online_text_entry",
                              points_possible: 10, workflow_state: "published")
    case kind
    when "handler"
      AssignmentConfigurationToolLookup.create!(assignment: a, tool_type: "Lti::MessageHandler",
        tool_product_code: family.product_code, tool_vendor_code: family.vendor_code, tool_resource_type_code: resource.resource_type_code)
    when "configured"
      AssignmentConfigurationToolLookup.create!(assignment: a, tool: tool)
    else
      a.update_column("#{kind}_enabled", true)
    end
    out["#{c == course ? '' : 'a2_'}#{kind}"] = a.id
  end
end
course.context_external_tools.find_by!(tool_id: "Quizzes 2").update_column(:lti_version, "1.3")
reg = Lti::Registration.create!(name: "New quiz", account: root, vendor: "Gate", workflow_state: "on",
                                 created_by: users["teach"], updated_by: users["teach"])
dk = DeveloperKey.create!(name: "Quiz", account: root, is_lti_key: true, workflow_state: "active",
                          public_jwk_url: "https://quiz.example.com/jwks", redirect_uris: ["https://quiz.example.com/launch"],
                          lti_registration: reg)
deployment = root.context_external_tools.create!(name: "New quiz", consumer_key: "quiz13", shared_secret: "gate",
  tool_id: "Quizzes 2", url: "https://quiz.example.com/launch", developer_key: dk, lti_version: "1.3")
Lti::ContextControl.create!(registration: reg, deployment:, account: root, path: "a#{root.id}.", available: true, workflow_state: "active")
quiz_course = root.courses.create!(name: "New quiz creation", workflow_state: "available")
quiz_course.enroll_teacher(users["teach"], enrollment_state: "active")
quiz_course.assignment_groups.create!(name: "Quizzes")
out[:quizcourse] = quiz_course.id
category = course.group_categories.create!(name: "Tags", non_collaborative: true)
tag = course.groups.create!(name: "Tag A", group_category: category, non_collaborative: true)
unit = course.context_modules.create!(name: "Module with tag")
unit.assignment_overrides.create!(set: tag)
unit.add_item(type: "assignment", id: out["configured"])

k5 = root.sub_accounts.create!(name: "K5")
k5.settings[:enable_as_k5_account] = { value: true }
k5.save!
role = Role.get_built_in_role("StudentEnrollment", root_account_id: root.id)
k5.role_overrides.create!(permission: :read_announcements, role:, enabled: false)
home = k5.courses.create!(name: "Homeroom", workflow_state: "available", homeroom_course: true, syllabus_body: "<p>Course plan</p>")
home.enroll_teacher(users["teach"], enrollment_state: "active")
home.enroll_student(users["stu"], enrollment_state: "active")
out[:home] = home.id
# A retained line item after the original tool binding was replaced.
stale = tool_asg(course, deployment, "Retained line item")
stale.send(:update_line_items, deployment)
stale.primary_resource_link.update_column(:resource_link_uuid, SecureRandom.uuid)
out[:stale] = stale.id
puts out.to_json
