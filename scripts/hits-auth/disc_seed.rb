# frozen_string_literal: true

# Gate 1 seed for hits-auth's discovery redirect (the OIDC seed plus an
# auth_discovery_url on the root account): three OpenID Connect providers whose token
# endpoints fail differently, a user, and Account.default's canvas provider.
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
root.settings[:auth_discovery_url] = ENV.fetch("DISCOVERY_URL", "https://discover.example.com/pick?x=1")
root.save!
canvas_ap = root.authentication_providers.active.where(auth_type: "canvas").first ||
            root.authentication_providers.create!(auth_type: "canvas")
mk = lambda do |**attrs|
  ap = AuthenticationProvider::OpenIDConnect.new(jit_provisioning: true, account: root, client_id: "audience",
                                                 client_secret: "secret", **attrs)
  ap.save!(validate: false)
  ap
end
ap1 = mk.call(authorize_url: "http://somewhere/oidc", issuer: "issuer")
ap2 = mk.call(authorize_url: "http://secondprovider/oidc", issuer: "https://secondprovider", token_url: "http://127.0.0.1:9/token")
ap3 = mk.call(authorize_url: "https://idp.example.com:8443/authorize", issuer: "third", token_url: "http://somewhere/token",
              login_attribute: "email", scope: "custom profile")
ap3.federated_attributes = { "name" => { "attribute" => "given_name" } }
ap3.save!(validate: false)
ap4 = mk.call(authorize_url: "http://somewhere/oidc?x=1", issuer: "fourth")
u = User.create!(name: "U", workflow_state: "registered")
p = u.pseudonyms.create!(account: root, unique_id: "u@example.com", password: "password123", password_confirmation: "password123")
puts JSON.generate({ root: root.id, canvas_ap: canvas_ap.id, ap1: ap1.id, ap2: ap2.id, ap3: ap3.id, ap4: ap4.id, u: u.id, u_p: p.id })
