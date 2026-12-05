# Group A: an authentication provider for the debugging route.
root = Account.find(seed["root"])
ap = root.authentication_providers.active.first || root.authentication_providers.create!(auth_type: "canvas")
extra = { auth_provider: ap.id }
