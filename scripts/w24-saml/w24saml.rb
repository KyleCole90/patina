# w24-saml gate 1: two roots trusting the fixtures' IdP (gen.rb), one by
# fingerprint (synthetic metadata), one by uploaded metadata that signs
# with config/saml.yml's key and logs in by eduPersonPrincipalName.
idp_fp = "__IDP_FP__"
idp_cert = "__IDP_CERT__"
sroot = Account.create!(name: "Saml Root")
sroot.settings[:saml_entity_id] = "http://canvas.example.com/saml2"
sroot.save!
sroot.authentication_providers.create!(auth_type: "canvas")
saac = sroot.authentication_providers.create!(auth_type: "saml", idp_entity_id: "https://idp.example.com/idp",
                                              log_in_url: "http://idp.example.com/sso", log_out_url: "http://idp.example.com/slo",
                                              certificate_fingerprint: idp_fp, sig_alg: nil)
suser = User.create!(name: "Saml User", workflow_state: "registered")
suser.pseudonyms.create!(account: sroot, unique_id: "user@example.com", authentication_provider: saac)
# the forged NameID in the tampered and XSW fixtures: a signature check that
# lets them through logs this user in instead of failing (gate 4)
auser = User.create!(name: "Saml Admin", workflow_state: "registered")
auser.pseudonyms.create!(account: sroot, unique_id: "admin@example.com", authentication_provider: saac)
sroot2 = Account.create!(name: "Saml Meta Root")
sroot2.settings[:saml_entity_id] = "http://canvas.example.com/saml2"
sroot2.save!
metadata = <<~XML
  <md:EntityDescriptor xmlns:md="urn:oasis:names:tc:SAML:2.0:metadata" xmlns:dsig="http://www.w3.org/2000/09/xmldsig#" entityID="https://idp.example.com/idp">
    <md:IDPSSODescriptor protocolSupportEnumeration="urn:oasis:names:tc:SAML:2.0:protocol" WantAuthnRequestsSigned="true">
      <md:KeyDescriptor use="signing"><dsig:KeyInfo><dsig:X509Data><dsig:X509Certificate>#{idp_cert}</dsig:X509Certificate></dsig:X509Data></dsig:KeyInfo></md:KeyDescriptor>
      <md:SingleLogoutService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="http://idp.example.com/slo?x=1" ResponseLocation="http://idp.example.com/slo-resp"/>
      <md:SingleSignOnService Binding="urn:oasis:names:tc:SAML:2.0:bindings:HTTP-Redirect" Location="http://idp.example.com/sso?tenant=a"/>
    </md:IDPSSODescriptor>
  </md:EntityDescriptor>
XML
maac = sroot2.authentication_providers.new(auth_type: "saml", login_attribute: "eduPersonPrincipalName", strip_domain_from_login_attribute: true)
maac.metadata = metadata
maac.sig_alg = "RSA-SHA256"
maac.save!
muser = User.create!(name: "Meta User", workflow_state: "registered")
muser.pseudonyms.create!(account: sroot2, unique_id: "eppn", authentication_provider: maac)
ids.merge!(sroot: sroot.id, saac: saac.id, sroot2: sroot2.id, maac: maac.id)

jroot = Account.create!(name: "SAML provisioning")
jroot.settings[:saml_entity_id] = "http://canvas.example.com/saml2"
jroot.save!
jaac = jroot.authentication_providers.create!(
  auth_type: "saml", idp_entity_id: "https://idp.example.com/idp", log_in_url: "http://idp.example.com/sso",
  certificate_fingerprint: idp_fp, jit_provisioning: true, federated_attributes: { "display_name" => "eduPersonPrincipalName" }
)
suser.pseudonyms.create!(account: jroot, unique_id: "user@example.com", authentication_provider: jaac)
ids[:jroot] = jroot.id
