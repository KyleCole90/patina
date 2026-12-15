# frozen_string_literal: true

# Gate 1 fixtures for w24-saml: IdP responses and logout messages signed
# (and encrypted to config/saml/samlcert.pem) with the saml2 gem, dated for
# the gate's frozen clock (2026-12-10T12:00:00Z). Run in the web container:
#   bundle exec ruby gen.rb /tmp/k/samlcert.pem > fixtures.json

require "bundler/setup"
require "saml2"
require "json"
require "openssl"
require "base64"
require "time"
require "zlib"

srand(4321)
T0 = Time.utc(2026, 12, 10, 11, 59, 50)
IDP_ENTITY = "https://idp.example.com/idp"
SP_ENTITY = "http://canvas.example.com/saml2"
ACS = "http://www.example.com/login/saml"
NS = SAML2::Namespaces::ALL

def make_cert(key, cn)
  cert = OpenSSL::X509::Certificate.new
  cert.version = 2
  cert.serial = rand(1..2**32)
  cert.subject = cert.issuer = OpenSSL::X509::Name.parse("/CN=#{cn}")
  cert.public_key = key.is_a?(OpenSSL::PKey::EC) ? key : key.public_key
  cert.not_before = Time.utc(2020, 1, 1)
  cert.not_after = Time.utc(2040, 1, 1)
  cert.sign(key, OpenSSL::Digest.new("SHA256"))
  cert
end

def b64cert(cert)
  Base64.strict_encode64(cert.to_der)
end

IDP_KEY = OpenSSL::PKey::RSA.new(2048)
SP_CERT_FILE = OpenSSL::X509::Certificate.new(File.read(ARGV[0]))
IDP_CERT = make_cert(IDP_KEY, "idp")
OTHER_KEY = OpenSSL::PKey::RSA.new(2048)
OTHER_CERT = make_cert(OTHER_KEY, "other")

def base_response(name_id: "user@example.com", attrs: true, id: nil, aid: nil)
  r = SAML2::Response.initiate(nil, SAML2::NameID.new(IDP_ENTITY), SAML2::NameID.new(name_id, SAML2::NameID::Format::EMAIL_ADDRESS))
  r.instance_variable_set(:@id, id) if id
  r.instance_variable_set(:@issue_instant, T0)
  r.destination = ACS
  r.in_response_to = "_req1"
  a = r.assertions.first
  a.instance_variable_set(:@id, aid) if aid
  a.instance_variable_set(:@issue_instant, T0)
  a.conditions.not_before = T0 - 5
  a.conditions.not_on_or_after = T0 + 300
  a.conditions << SAML2::Conditions::AudienceRestriction.new([SP_ENTITY])
  a.subject.confirmation.not_on_or_after = T0 + 300
  a.subject.confirmation.recipient = ACS
  a.subject.confirmation.in_response_to = "_req1"
  a.statements.first.authn_instant = T0
  a.statements.first.session_index = "_sess1"
  if attrs
    a.statements << SAML2::AttributeStatement.new([
      SAML2::Attribute.create("eduPersonPrincipalName", "eppn@example.com"),
      SAML2::Attribute.new("email", "e@example.com"),
      SAML2::Attribute.new("groups", %w[a b]),
      SAML2::Attribute.new("flag", true),
    ])
  end
  Nokogiri::XML(r.to_s)
end

def sign!(node, key: IDP_KEY, cert: IDP_CERT, alg: "sha256", canon: nil, sig_alg: nil)
  node.set_id_attribute("ID")
  opts = { cert: cert.to_pem, key: key.to_pem, digest_alg: alg, signature_alg: sig_alg || "rsa-#{alg}", uri: "##{node["ID"]}" }
  opts[:canon_alg] = canon if canon
  node.sign!(**opts)
  sig = node.at_xpath("dsig:Signature", NS)
  issuer = node.at_xpath("saml:Issuer", NS)
  issuer ? issuer.add_next_sibling(sig) : node.children.first.add_previous_sibling(sig)
  node
end

def assertion(doc)
  doc.at_xpath("/samlp:Response/saml:Assertion", NS)
end

def encrypt!(doc, block: "aes256-cbc", transport: "rsa-oaep-mgf1p")
  a = assertion(doc)
  wrapper = Nokogiri::XML::Node.new("EncryptedAssertion", doc)
  wrapper.namespace = doc.root.namespace_definitions.find { |n| n.prefix == "saml" } || wrapper.add_namespace_definition("saml", SAML2::Namespaces::SAML)
  a.add_previous_sibling(wrapper)
  wrapper.add_child(a)
  a.encrypt_with(key: SP_CERT_FILE.public_key.to_pem, block_encryption: block, key_transport: transport)
  doc
end


OUT = { "idp_cert" => b64cert(IDP_CERT), "idp_fp" => SAML2::KeyInfo.format_fingerprint(OpenSSL::Digest::SHA1.hexdigest(IDP_CERT.to_der)) }

def put(name, doc)
  OUT[name] = Base64.strict_encode64(doc.is_a?(String) ? doc : doc.to_xml)
end

def named(name_id) = base_response(name_id:)

d = base_response; sign!(assertion(d)); put("assertion_signed", d)
d = base_response; sign!(assertion(d)); sign!(d.root); put("both_signed", d)
d = base_response; sign!(d.root); put("response_signed", d)
d = base_response; sign!(assertion(d)); encrypt!(d); put("encrypted", d)
d = base_response; encrypt!(d); sign!(d.root); put("encrypted_response_signed", d)
d = base_response; sign!(assertion(d), key: OTHER_KEY, cert: OTHER_CERT); put("wrong_cert", d)
d = base_response; sign!(assertion(d)); assertion(d).at_xpath("saml:Subject/saml:NameID", NS).content = "admin@example.com"; put("tampered", d)
d = base_response; sign!(assertion(d)); dv = assertion(d).at_xpath("dsig:Signature/dsig:SignedInfo/dsig:Reference/dsig:DigestValue", NS); dv.content = Base64.strict_encode64("x" * 32); put("tampered_digest", d)
d = base_response; sign!(assertion(d)); evil = assertion(d).dup; evil["ID"] = "_evil"; evil.at_xpath("saml:Subject/saml:NameID", NS).content = "admin@example.com"; evil.at_xpath("dsig:Signature", NS)&.remove; assertion(d).add_previous_sibling(evil); put("xsw_evil_first", d)
d = base_response; sign!(assertion(d)); orig = assertion(d); evil = orig.dup; evil["ID"] = "_evil3"; evil.at_xpath("saml:Subject/saml:NameID", NS).content = "admin@example.com"; sig = orig.at_xpath("dsig:Signature", NS); evil.at_xpath("dsig:Signature", NS).replace(sig.dup); orig.at_xpath("dsig:Signature", NS).remove; adv = Nokogiri::XML::Node.new("Advice", d); adv.namespace = orig.namespace; evil.at_xpath("saml:Conditions", NS).add_next_sibling(adv); adv.add_child(orig); d.root.add_child(evil); put("xsw_advice", d)
d = base_response; a = assertion(d); a.at_xpath("saml:Conditions", NS)["NotOnOrAfter"] = (T0 - 60).iso8601; a.at_xpath("saml:Conditions", NS)["NotBefore"] = (T0 - 600).iso8601; sign!(a); put("expired", d)
d = base_response; d.root.at_xpath("saml:Assertion/saml:Conditions/saml:AudienceRestriction/saml:Audience", NS).content = "http://other/sp"; sign!(assertion(d)); put("wrong_audience", d)
d = base_response; put("unsigned", d)
d = named("nobody@example.com"); sign!(assertion(d)); put("unknown_user", d)
d = base_response; d.root.at_xpath("saml:Issuer", NS).content = "https://stranger.example.com"; assertion(d).at_xpath("saml:Issuer", NS).content = "https://stranger.example.com"; sign!(assertion(d)); put("unknown_issuer", d)
d = base_response; d.root.at_xpath("saml:Issuer", NS).remove; assertion(d).at_xpath("saml:Issuer", NS).content = "https://stranger.example.com"; sign!(assertion(d)); put("unknown_issuer_assertion_only", d)
d = base_response; d.root.at_xpath("saml:Assertion/saml:Conditions", NS).add_child(Nokogiri::XML::Node.new("OneTimeUse", d).tap { |n| n.namespace = d.root.namespace_definitions.find { |x| x.prefix == "saml" } }); sign!(assertion(d)); put("one_time_use", d)
d = base_response; d.root.at_xpath("samlp:Status/samlp:StatusCode", NS)["Value"] = SAML2::Status::RESPONDER; sign!(d.root); put("status_responder", d)

# logout messages from the IdP
def lreq(name_id: "user@example.com", fmt: SAML2::NameID::Format::EMAIL_ADDRESS, issuer: IDP_ENTITY)
  idp = SAML2::IdentityProvider.new
  idp.single_logout_services << SAML2::Endpoint.new("http://www.example.com/login/saml/logout", SAML2::Bindings::HTTPRedirect::URN)
  r = SAML2::LogoutRequest.initiate(idp, SAML2::NameID.new(issuer), SAML2::NameID.new(name_id, fmt), "_sess1")
  r.instance_variable_set(:@id, "_lreq1")
  r.instance_variable_set(:@issue_instant, T0)
  r
end

def lresp(code, issuer: IDP_ENTITY)
  r = SAML2::LogoutResponse.new
  r.issuer = SAML2::NameID.new(issuer)
  r.destination = "http://www.example.com/login/saml/logout"
  r.in_response_to = "_out1"
  r.status.code = code
  r.instance_variable_set(:@id, "_lresp1")
  r.instance_variable_set(:@issue_instant, T0)
  r
end

def query(msg, key: nil, relay: nil)
  url = SAML2::Bindings::HTTPRedirect.encode(msg, private_key: key, sig_alg: SAML2::Bindings::HTTPRedirect::SigAlgs::RSA_SHA256, relay_state: relay)
  url.split("?", 2).last
end

OUT["q_lresp_ok"] = query(lresp(SAML2::Status::SUCCESS))
OUT["q_lresp_fail"] = query(lresp(SAML2::Status::RESPONDER))
OUT["q_lresp_unknown"] = query(lresp(SAML2::Status::SUCCESS, issuer: "https://stranger.example.com"))
OUT["q_lreq"] = query(lreq, relay: "rs1")
OUT["q_lreq_mismatch"] = query(lreq(name_id: "someone@example.com"))
OUT["q_lreq_signed"] = query(lreq, key: IDP_KEY, relay: "rs2")
OUT["q_lreq_badsig"] = query(lreq, key: OTHER_KEY)
OUT["post_lreq_unsigned"] = Base64.strict_encode64(lreq.to_s)
l = Nokogiri::XML(lreq.to_s); sign!(l.root); OUT["post_lreq_signed"] = Base64.strict_encode64(l.to_xml)
puts JSON.generate(OUT)
