admin, admin_p = make_user(root, "Metadata Admin")
root.account_users.create!(user: admin)
admin_t = admin.access_tokens.create!(purpose: "Metadata tests").full_token
ap = root.authentication_providers.create!(auth_type: "saml", idp_entity_id: "old", log_in_url: "https://idp.example.edu/old")
ap.update_column(:metadata_uri, "http://w26-metadata:8080/saml")
ids.merge!(meta_p: admin_p.id, meta_token: admin_t, old: ap.id)
