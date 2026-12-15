provider = root.authentication_providers.new(auth_type: "ldap", auth_host: ENV.fetch("LDAP_HOST"), auth_port: 389,
                                            auth_over_tls: nil, auth_base: "dc=example,dc=com", auth_filter: "(uid={{login}})",
                                            auth_username: "cn=admin,dc=example,dc=com", auth_password: "adminpw")
provider.save!(validate: false)
user_p.update_columns(unique_id: "ldapuser1", unique_id_normalized: "ldapuser1", authentication_provider_id: provider.id)
ids.merge!(ap: provider.id)
