# frozen_string_literal: true

AuthenticationProvider::SamlIdpDiscovery.create!(account: sso, discovery_service_url: "https://discovery.example.com/select?app=canvas")
ids[:session_token] = Timecop.freeze(Time.utc(2026, 12, 10, 12)) { SessionToken.new(user_p.global_id).to_s }
