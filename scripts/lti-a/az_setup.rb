# Appended to lti13/lt_setup.rb (minus its last line) by az.sh: gives each
# side's key a redirect URI, and adds a second key whose binding is off.
%w[rails rust].each do |side|
  DeveloperKey.find(out[side][:key]).update!(redirect_uris: ["https://www.tool.com/launch", "https://www.tool.com/q?x=1"])
  k = DeveloperKey.new(account: Account.default, redirect_uris: ["https://www.tool.com/launch"])
  k.generate_rsa_keypair!
  k.save!
  k.developer_key_account_bindings.first&.update!(workflow_state: "off")
  out[side][:off] = k.global_id
end
puts JSON.generate(out)
