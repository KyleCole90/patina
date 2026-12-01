# frozen_string_literal: true
# Fixture for conferences recording_ready (w16 media-services): conferences_api_spec's
# conference. The spec stubs WebConference.plugins in its own process, so the server has
# no BigBlueButton plugin; insert the row as the spec's create! leaves it.
require "json"
# conferences_api_spec's before(:once)
PluginSetting.find_or_create_by!(name: "wimba") { |ps| ps.settings = { domain: "wimba.test" } }
u = User.create!(name: "MS16 Conf")
tok = u.access_tokens.create!(purpose: "ms16").full_token
c = Course.create!(name: "MS16 conf", account: Account.default)
now = Time.now.utc
ids = BigBlueButtonConference.insert_all!([{ title: "Course Web Conference", conference_type: "BigBlueButton",
                                            conference_key: "conf_key", context_id: c.id, context_type: "Course",
                                            user_id: u.id, type: "BigBlueButtonConference", uuid: SecureRandom.alphanumeric(40),
                                            settings: { record: false }, root_account_id: c.root_account_id,
                                            created_at: now, updated_at: now }], returning: [:id])
puts({ token: tok, course: c.id, conf: ids.rows[0][0] }.to_json)
