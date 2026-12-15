# Append to seed.rb for group, account and LTI 2 messages.
group = course.groups.create!(name: "Test group", workflow_state: "available")
group.add_user(s1)
tool = root.context_external_tools.create!(name: "Account 11", consumer_key: "dev", shared_secret: "secret", url: "https://test.example.org/launch", domain: "test.example.org", privacy_level: "public", settings: { "account_navigation" => {"text" => "Nav"}, "resource_selection" => {"text" => "Picker"}, "editor_button" => {"text"=>"Editor","icon_url"=>"https://test.example.org/icon.png"} })
family = Lti::ProductFamily.create!(vendor_code: "test", product_code: "messages", vendor_name: "Test Vendor", root_account: root)
guid = SecureRandom.uuid
proxy = Lti::ToolProxy.create!(context: root, guid: guid, shared_secret: "proxy_shared_secret_123", product_family: family, product_version: "1.0", lti_version: "LTI-2p0", workflow_state: "active",
 raw_data: {"@context" => ["http://purl.imsglobal.org/ctx/lti/v2/ToolProxy"], "@type" => "ToolProxy", "lti_version"=>"LTI-2p0", "tool_proxy_guid"=>guid, "enabled_capability"=>["Person.name.full","Context.title","Canvas.user.id"], "tool_profile"=>{"resource_handler"=>[]}, "security_contract"=>{"shared_secret"=>"proxy_shared_secret_123","tool_service"=>[]}})
Lti::ToolProxyBinding.create!(tool_proxy: proxy, context: root, enabled: true)
rh = proxy.resources.create!(resource_type_code:"instructure.com:default", name:"Test Messages")
mh = rh.message_handlers.create!(message_type:"basic-lti-launch-request",launch_path:"https://tool2.example.com/start",capabilities:["Person.email.primary"],parameters:[{"name"=>"uid","variable"=>"Canvas.user.id"},{"name"=>"constant","fixed"=>"cookie"}])
rh.message_handlers.create!(message_type:"ToolProxyUpdateRequest",launch_path:"https://tool2.example.com/update")
%w[link bad].each do |link|
  Lti::Link.create!(resource_link_id: link, vendor_code: family.vendor_code, product_code: family.product_code, resource_type_code: rh.resource_type_code, resource_url: "https://#{link=='bad' ? 'wrong' : 'tool2'}.example.com/link")
end
puts JSON.generate(root: root.id, course: course.id, group: group.id, tool: tool.id, etool: etool.id, admin_p: admin_p.id, teacher_p: teacher_p.id, s1_p: s1_p.id, outsider_p: outsider_p.id, proxy: proxy.id, mh: mh.id)
