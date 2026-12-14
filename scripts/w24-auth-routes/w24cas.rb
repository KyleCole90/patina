# w24 auth-routes round 2: CAS against the fake server at w24-idp-1
# (rust/scripts/w24-auth-routes/idp.py, /cas/proxyValidate). The ticket names
# the scenario.
croot = Account.create!(name: "Cas Root")
croot.authentication_providers.create!(auth_type: "canvas")
caac = croot.authentication_providers.create!(auth_type: "cas", auth_base: "http://w24-idp-1:8080/cas")
other_cas = croot.authentication_providers.create!(auth_type: "cas", auth_base: "http://w24-idp-1:8080/cas")
cas_user = User.create!(name: "Cas User", workflow_state: "registered")
cas_user.pseudonyms.create!(account: croot, unique_id: "cas.user", authentication_provider: caac)
# no provider: found through `[nil, self]`, then attached to this one
plain = User.create!(name: "Cas Plain", workflow_state: "pre_registered")
plain.pseudonyms.create!(account: croot, unique_id: "cas.plain", password: "password123", password_confirmation: "password123")
other = User.create!(name: "Cas Other", workflow_state: "registered")
other.pseudonyms.create!(account: croot, unique_id: "cas.other", authentication_provider: other_cas)
gone = User.create!(name: "Cas Gone", workflow_state: "registered")
gone.pseudonyms.create!(account: croot, unique_id: "cas.gone", authentication_provider: caac)
gone.update_columns(workflow_state: "deleted")
ids.merge!(croot: croot.id, caac: caac.id, other_cas: other_cas.id)
# a CAS server that refuses connections
droot = Account.create!(name: "Cas Down Root")
droot.authentication_providers.create!(auth_type: "canvas")
droot.authentication_providers.create!(auth_type: "cas", auth_base: "http://w24-idp-1:9/cas")
ids.merge!(droot: droot.id)
