providers = [google, microsoft, clever,
             AuthenticationProvider::Apple.create!(account: sso, client_id: "a-client", client_secret: "s"),
             AuthenticationProvider::GitHub.create!(account: sso, client_id: "gh-client", client_secret: "s"),
             AuthenticationProvider::Facebook.create!(account: sso, app_id: "fb-client", app_secret: "s"),
             AuthenticationProvider::LinkedIn.create!(account: sso, client_id: "li-client", client_secret: "s")]
providers.each do |provider|
  p_id = (provider == microsoft) ? "tenant#oid" : "#{provider.auth_type}.user"
  sso_user.pseudonyms.create!(account: sso, unique_id: p_id, authentication_provider: provider)
end
