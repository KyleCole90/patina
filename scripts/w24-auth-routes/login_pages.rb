# frozen_string_literal: true

# Run after the shared seed, retaining the original roots as controls.
def login_root(name, registration: nil, locale: "en", captcha: false)
  account = Account.create!(name:, default_locale: locale, default_time_zone: "UTC")
  account.canvas_authentication_provider.update!(self_registration: registration, enable_captcha: captcha)
  account
end

observer = login_root("Parents", registration: "observer")
observer.settings[:login_handle_name] = "Parent & student"
observer.settings[:require_email_for_registration] = true
observer.settings[:password_policy] = { minimum_character_length: "12" }
observer.save!
spanish = login_root("Español", locale: "es", registration: "all")
french = login_root("Français", locale: "fr", registration: "observer")
ldap = login_root("Directory")
ldap.authentication_providers.create!(auth_type: "ldap", auth_host: "ldap.example.test", auth_port: 389,
                                      auth_base: "dc=example,dc=test", auth_filter: "(uid={{login}})")
indexed = login_root("Indexed")
indexed.settings[:enable_search_indexing] = true
indexed.save!
modern = login_root("Modern")
modern.settings[:enable_search_indexing] = true
modern.save!
modern.enable_feature!(:login_registration_ui_identity)
captcha = login_root("Captcha", captcha: true)
if ENV["AUTH_BRAND"] == "1"
  Setting.set("deferred_js_bundles", "login,mobile_login")
  brand = BrandConfig.create!(variables: { "ic-brand-primary" => "#654321" })
  spanish.update!(brand_config_md5: brand.md5)
end
ids.merge!(observer: observer.id, spanish: spanish.id, french: french.id, ldap: ldap.id,
           indexed: indexed.id, modern: modern.id, captcha: captcha.id)
