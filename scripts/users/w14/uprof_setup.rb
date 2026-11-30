# frozen_string_literal: true
# GET /api/v1/users/:id/profile: own locale, include[]=user_services; PUT time_zone.
require_relative "_reset"
root = Account.default
mk = lambda do |name, locale = nil|
  u = User.create!(name:, workflow_state: "registered", locale:)
  p = u.pseudonyms.create!(account: root, unique_id: "#{name.downcase.tr(' ', '_')}@example.com")
  [u, p]
end
es, esp = mk.call("Es User", "es")
bad, badp = mk.call("Bad Locale", "xx")
plain, plainp = mk.call("Plain User")
admin, adminp = mk.call("Ad Min")
root.account_users.create!(user: admin)
plain.user_services.create!(service: "diigo", service_user_name: "d", service_user_id: "d", visible: false)
plain.user_services.create!(service: "gone", service_user_name: "u", service_user_id: "u", visible: true)
plain.user_services.create!(service: "google_drive", service_user_name: "g", service_user_id: "g", visible: true)
puts({ es: [es.id, esp.id], bad: [bad.id, badp.id], plain: [plain.id, plainp.id], admin: [admin.id, adminp.id] }.to_json)
