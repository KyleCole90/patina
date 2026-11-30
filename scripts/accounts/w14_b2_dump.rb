# frozen_string_literal: true
require "json"
a = Account.default.reload
raw = a.read_attribute_before_type_cast(:settings).to_s
s = YAML.unsafe_load(raw) || {}
key = s[:encrypted_slack_key] && Canvas::Security.decrypt_password(s[:encrypted_slack_key], s[:encrypted_slack_key_salt], "instructure_slack_encrypted_key")
puts({ slack: key, raw_shape: raw.gsub(/[A-Za-z0-9+\/=]{8,}/, "B64") }.to_json)
