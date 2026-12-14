# frozen_string_literal: true

# Fixture generator for canvas-xmlsec: signs and encrypts SAML responses
# with the saml2 gem and libxmlsec1 (nokogiri-xmlsec-instructure), and
# records what saml2 decides about each, so the Rust checker can be held
# to the same verdicts. Run inside the web container:
#   bundle exec ruby gen.rb > saml_cases.json
# (see README in this directory).

require "bundler/setup"
require "saml2"
require "json"
require "openssl"
require "base64"
require "time"

srand(1234)
T0 = Time.utc(2026, 12, 1, 12, 0, 0)
IDP_ENTITY = "https://idp.example.com/idp"
SP_ENTITY = "http://canvas.example.com/saml2"
ACS = "http://canvas.example.com/login/saml"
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
IDP_CERT = make_cert(IDP_KEY, "idp")
OTHER_KEY = OpenSSL::PKey::RSA.new(2048)
OTHER_CERT = make_cert(OTHER_KEY, "other")
SP_KEY = OpenSSL::PKey::RSA.new(2048)
SP_CERT = make_cert(SP_KEY, "sp")
EC_KEY = OpenSSL::PKey::EC.generate("prime256v1")
EC_CERT = make_cert(EC_KEY, "ec")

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
  a.encrypt_with(key: SP_CERT.public_key.to_pem, block_encryption: block, key_transport: transport)
  doc
end

def sp_entity(keys: [SP_KEY])
  e = SAML2::Entity.new
  e.entity_id = SP_ENTITY
  sp = SAML2::ServiceProvider.new
  sp.private_keys = keys
  e.roles << sp
  e
end

def idp_entity(certs: [IDP_CERT], fingerprints: [], keys: [])
  e = SAML2::Entity.new
  e.entity_id = IDP_ENTITY
  idp = SAML2::IdentityProvider.new
  certs.each { |c| idp.keys << SAML2::KeyDescriptor.new(b64cert(c), SAML2::KeyDescriptor::Type::SIGNING) }
  keys.each do |k|
    kd = SAML2::KeyDescriptor.new(nil, SAML2::KeyDescriptor::Type::SIGNING)
    kd.key = k
    idp.keys << kd
  end
  idp.fingerprints = fingerprints
  e.roles << idp
  e
end

CASES = []

def record(name, xml, certs: [IDP_CERT], fingerprints: [], keys: [], sp_keys: [SP_KEY], time: T0 + 10, ignore_audience: false, note: nil)
  xml = xml.is_a?(String) ? xml : xml.to_xml
  result = begin
    resp = SAML2::Response.parse(xml)
    errors = resp.validate(service_provider: sp_entity(keys: sp_keys), identity_provider: idp_entity(certs:, fingerprints:, keys:),
                           verification_time: time, ignore_audience_condition: ignore_audience)
    a = resp.assertions.first
    { "errors" => errors, "name_id" => a&.subject&.name_id&.id,
      "attributes" => (a&.attribute_statements&.first&.to_h rescue "raised"),
      "session_index" => a&.authn_statements&.first&.session_index }
  rescue => e
    { "raised" => "#{e.class}: #{e.message}" }
  end
  CASES << { "name" => name, "xml" => xml, "idp_certs" => certs.map { |c| b64cert(c) }, "idp_fingerprints" => fingerprints,
             "idp_keys" => keys.map { |k| k.public_to_pem }, "sp_keys" => sp_keys.map(&:to_pem),
             "time" => time.iso8601, "ignore_audience" => ignore_audience, "note" => note }.merge(result)
end

fp = SAML2::KeyInfo.format_fingerprint(OpenSSL::Digest::SHA1.hexdigest(IDP_CERT.to_der))

d = base_response; sign!(assertion(d)); record("assertion_signed", d)
d = base_response; sign!(assertion(d), alg: "sha1"); record("assertion_signed_sha1", d)
d = base_response; sign!(assertion(d), alg: "sha512"); record("assertion_signed_sha512", d)
d = base_response; sign!(assertion(d), canon: "c14n"); record("assertion_signed_c14n", d)
d = base_response; sign!(assertion(d), canon: "c14n-with-comments"); record("assertion_signed_c14n_comments", d)
d = base_response; assertion(d).at_xpath("saml:Subject", NS).add_previous_sibling(Nokogiri::XML::Comment.new(d, " note ")); sign!(assertion(d), canon: "exc-c14n-with-comments"); record("assertion_signed_exc_comments", d)
d = base_response; sign!(d.root); record("response_signed", d)
d = base_response; sign!(d.root, canon: "c14n"); record("response_signed_c14n", d)
d = base_response; sign!(assertion(d)); sign!(d.root); record("both_signed", d)
d = base_response; sign!(assertion(d), key: EC_KEY, cert: EC_CERT, sig_alg: "ecdsa-sha256"); record("assertion_signed_ecdsa", d, certs: [EC_CERT])
d = base_response; sign!(assertion(d)); record("fingerprint_only", d, certs: [], fingerprints: [fp])
d = base_response; sign!(assertion(d)); record("fingerprint_upper_nocolon", d, certs: [], fingerprints: [fp.delete(":").upcase])
d = base_response; sign!(assertion(d)); record("fingerprint_mismatch", d, certs: [], fingerprints: ["00:11"])
d = base_response; sign!(assertion(d)); record("key_only", d, certs: [], keys: [IDP_KEY.public_key])
d = base_response; sign!(assertion(d)); record("wrong_cert", d, certs: [OTHER_CERT])
d = base_response; sign!(assertion(d), key: OTHER_KEY, cert: OTHER_CERT); record("signed_by_other_with_fingerprint", d, certs: [], fingerprints: [fp])
d = base_response; sign!(assertion(d)); record("no_keys_configured", d, certs: [])
d = base_response; record("unsigned", d)
d = base_response; sign!(assertion(d)); assertion(d).at_xpath("saml:Subject/saml:NameID", NS).content = "admin@example.com"; record("tampered_nameid", d)
d = base_response; sign!(d.root); d.root.at_xpath("saml:Assertion/saml:Subject/saml:NameID", NS).content = "admin@example.com"; record("tampered_nameid_response_signed", d)
d = base_response; sign!(assertion(d)); sv = assertion(d).at_xpath("dsig:Signature/dsig:SignatureValue", NS); s = Base64.decode64(sv.content); s.setbyte(10, s.getbyte(10) ^ 1); sv.content = Base64.strict_encode64(s); record("tampered_signature_value", d)
d = base_response; sign!(assertion(d)); dv = assertion(d).at_xpath("dsig:Signature/dsig:SignedInfo/dsig:Reference/dsig:DigestValue", NS); dv.content = Base64.strict_encode64("x" * 32); record("tampered_digest_value", d)
d = base_response; sign!(assertion(d)); nid = assertion(d).at_xpath("saml:Subject/saml:NameID", NS); nid.children.first.content = "user@exa"; nid.add_child(Nokogiri::XML::Comment.new(d, "x")); nid.add_child(Nokogiri::XML::Text.new("mple.com", d)); record("comment_in_nameid_after_signing", d)
d = base_response; nid = assertion(d).at_xpath("saml:Subject/saml:NameID", NS); nid.children.first.content = "admin@example.com"; nid.add_child(Nokogiri::XML::Comment.new(d, "x")); nid.add_child(Nokogiri::XML::Text.new(".evil.com", d)); sign!(assertion(d)); record("comment_in_nameid_signed", d)
d = base_response; sign!(assertion(d)); record("expired", d, time: T0 + 301)
d = base_response; sign!(assertion(d)); record("not_yet_valid", d, time: T0 - 10)
d = base_response; sign!(assertion(d)); record("wrong_audience_entity", d.to_xml.gsub(SP_ENTITY, "http://other.example.com/saml2"))
d = base_response; d.root.at_xpath("saml:Assertion/saml:Conditions/saml:AudienceRestriction/saml:Audience", NS).content = "http://other/sp"; sign!(assertion(d)); record("wrong_audience", d)
d = base_response; d.root.at_xpath("saml:Assertion/saml:Conditions/saml:AudienceRestriction/saml:Audience", NS).content = "http://other/sp"; sign!(assertion(d)); record("wrong_audience_ignored", d, ignore_audience: true)
d = base_response; d.root.at_xpath("saml:Issuer", NS).content = "https://evil.example.com"; sign!(assertion(d)); record("wrong_issuer", d)
d = base_response; d.root.at_xpath("samlp:Status/samlp:StatusCode", NS)["Value"] = SAML2::Status::RESPONDER; sign!(d.root); record("status_responder", d)
d = base_response; d.root.at_xpath("saml:Assertion/saml:Conditions", NS).add_child(Nokogiri::XML::Node.new("OneTimeUse", d).tap { |n| n.namespace = d.root.namespace_definitions.find { |x| x.prefix == "saml" } }); sign!(assertion(d)); record("one_time_use", d)
d = base_response; d.root.at_xpath("saml:Assertion/saml:Conditions", NS).add_child(Nokogiri::XML::Node.new("ProxyRestriction", d).tap { |n| n.namespace = d.root.namespace_definitions.find { |x| x.prefix == "saml" } }); sign!(assertion(d)); record("proxy_restriction", d)
d = base_response; a = assertion(d); a.at_xpath("saml:Conditions", NS).remove; sign!(a); record("no_conditions_recent", d)
d = base_response; a = assertion(d); a.at_xpath("saml:Conditions", NS).remove; sign!(a); record("no_conditions_stale", d, time: T0 + 301)
d = base_response(attrs: false); sign!(assertion(d)); record("no_attributes", d)

# XSW: wrap or duplicate the signed assertion
d = base_response; sign!(assertion(d)); evil = assertion(d).dup; evil["ID"] = "_evil"; evil.at_xpath("saml:Subject/saml:NameID", NS).content = "admin@example.com"; evil.at_xpath("dsig:Signature", NS)&.remove; assertion(d).add_previous_sibling(evil); record("xsw_evil_first_unsigned", d)
d = base_response; sign!(assertion(d)); orig = assertion(d); evil = orig.dup; evil.at_xpath("saml:Subject/saml:NameID", NS).content = "admin@example.com"; evil.at_xpath("dsig:Signature", NS).remove; orig.add_previous_sibling(evil); record("xsw_same_id_twice", d)
d = base_response; sign!(assertion(d)); orig = assertion(d); evil = orig.dup; evil.at_xpath("saml:Subject/saml:NameID", NS).content = "admin@example.com"; sig = evil.at_xpath("dsig:Signature", NS); ext = Nokogiri::XML::Node.new("Extensions", d); ext.namespace = d.root.namespace; d.root.at_xpath("saml:Issuer", NS).add_next_sibling(ext); orig.remove; orig["ID"] = orig["ID"]; ext.add_child(orig); evil["ID"] = "_evil2"; record("xsw_original_in_extensions", d)
d = base_response; sign!(assertion(d)); orig = assertion(d); evil = orig.dup; evil["ID"] = "_evil3"; evil.at_xpath("saml:Subject/saml:NameID", NS).content = "admin@example.com"; sig = orig.at_xpath("dsig:Signature", NS); evil.at_xpath("dsig:Signature", NS).replace(sig.dup); orig.at_xpath("dsig:Signature", NS).remove; adv = Nokogiri::XML::Node.new("Advice", d); adv.namespace = orig.namespace; evil.at_xpath("saml:Conditions", NS).add_next_sibling(adv); adv.add_child(orig); d.root.add_child(evil); record("xsw_original_in_advice", d)
d = base_response; sign!(d.root); orig = d.root.dup; evil = d.root; evil["ID"] = "_evilresp"; evil.at_xpath("saml:Assertion/saml:Subject/saml:NameID", NS).content = "admin@example.com"; evil.at_xpath("dsig:Signature", NS).add_child(orig.tap { |o| o.at_xpath("dsig:Signature", NS).remove }) rescue nil; record("xsw_response_wrapped", d)
d = base_response; sign!(d.root); s = d.to_xml.sub("user@example.com", "admin@example.com"); record("response_signed_tampered_text", s)

# encryption
d = base_response; sign!(assertion(d)); encrypt!(d); record("encrypted_signed_assertion", d)
d = base_response; encrypt!(d); sign!(d.root); record("encrypted_response_signed", d)
d = base_response; encrypt!(d); record("encrypted_unsigned", d)
d = base_response; sign!(assertion(d)); encrypt!(d, block: "aes128-cbc"); record("encrypted_aes128", d)
d = base_response; sign!(assertion(d)); encrypt!(d, block: "aes128-gcm"); record("encrypted_aes128_gcm", d)
d = base_response; sign!(assertion(d)); encrypt!(d, block: "aes256-gcm"); record("encrypted_aes256_gcm", d)
d = base_response; sign!(assertion(d)); encrypt!(d, transport: "rsa-1_5"); record("encrypted_rsa15", d)
d = base_response; sign!(assertion(d)); encrypt!(d); record("encrypted_no_sp_key", d, sp_keys: [])
d = base_response; sign!(assertion(d)); encrypt!(d); record("encrypted_wrong_sp_key", d, sp_keys: [OTHER_KEY])
d = base_response; sign!(assertion(d)); encrypt!(d); cv = d.at_xpath("//xenc:EncryptedData/xenc:CipherData/xenc:CipherValue", NS); c = Base64.decode64(cv.content); c.setbyte(40, c.getbyte(40) ^ 1); cv.content = Base64.strict_encode64(c); record("encrypted_tampered_ciphertext", d)
d = base_response; sign!(assertion(d)); encrypt!(d); d.at_xpath("//saml:EncryptedAssertion", NS).add_previous_sibling(assertion(base_response).tap { |a| a["ID"] = "_plain"; a.at_xpath("saml:Subject/saml:NameID", NS).content = "admin@example.com" }); record("encrypted_plus_unsigned_plain", d)

# doctype (Nokogiri parses it; the Rust port refuses any DTD)
d = base_response; sign!(assertion(d)); record("doctype", d.to_xml.sub("?>", "?>\n<!DOCTYPE foo>"), note: "rust refuses DTDs")

# c14n vectors: Nokogiri's canonical forms
C14N = []
docs = [
  %(<doc xmlns="urn:d" xmlns:a="urn:a" xmlns:b="urn:b"><a:e b:x="1" y="2" a:y="3">t&amp;&lt;&gt;"'\r</a:e><!-- c --><f xmlns=""><?pi data?><g/></f><a:h xmlns:a="urn:a2"/></doc>),
  %(<?xml version="1.0"?>\n<?top x?>\n<!-- before -->\n<r xml:lang="en" xmlns:x="urn:x" xmlns:y="urn:y"><x:s xml:space="preserve" a="&#9;&#10;&#13; v"><y:t/><u xmlns:x="urn:x">  <![CDATA[<cd>&]]>  </u></x:s></r>\n<!-- after -->),
  base_response.to_xml,
]
docs.each_with_index do |xml, i|
  doc = Nokogiri::XML(xml)
  doc.xpath("//*").each_with_index do |node, j|
    next if j > 12
    [[Nokogiri::XML::XML_C14N_1_0, nil], [Nokogiri::XML::XML_C14N_EXCLUSIVE_1_0, nil], [Nokogiri::XML::XML_C14N_EXCLUSIVE_1_0, ["x", "#default"]]].each do |mode, incl|
      [false, true].each do |comments|
        sub = Nokogiri::XML(xml)
        target = sub.xpath("//*")[j]
        inside = ->(x) { x == target || (x.respond_to?(:ancestors) && x.ancestors.include?(target)) }
        out = sub.canonicalize(mode, incl, comments) { |n, parent| (n.is_a?(Nokogiri::XML::Namespace) || n.is_a?(Nokogiri::XML::Attr)) ? inside.(parent) : inside.(n) }
        C14N << { "doc" => xml, "index" => j, "mode" => mode == Nokogiri::XML::XML_C14N_1_0 ? "c14n" : "exc", "prefixes" => incl || [], "comments" => comments, "out" => out }
      end
    end
  end
  [Nokogiri::XML::XML_C14N_1_0, Nokogiri::XML::XML_C14N_EXCLUSIVE_1_0].each do |mode|
    [false, true].each do |comments|
      C14N << { "doc" => xml, "index" => -1, "mode" => mode == Nokogiri::XML::XML_C14N_1_0 ? "c14n" : "exc", "prefixes" => [], "comments" => comments, "out" => doc.canonicalize(mode, nil, comments) }
    end
  end
end

# schema verdicts: libxml2 through saml2's schema sets
SCHEMA = []
def schema_case(name, xml, set = :protocol)
  errs = (set == :protocol ? SAML2::Schemas.protocol : SAML2::Schemas.metadata).validate(Nokogiri::XML(xml)).map(&:to_s)
  SCHEMA << { "name" => name, "set" => set.to_s, "xml" => xml, "errors" => errs }
end
CASES.each { |c| schema_case(c["name"], c["xml"]) }
good = base_response.tap { |d| sign!(assertion(d)) }.to_xml
schema_case("inclusive_ns_in_canon", good.sub(%r{<ds:CanonicalizationMethod Algorithm="([^"]*)"/>}, '<ds:CanonicalizationMethod Algorithm="\\1"><ec:InclusiveNamespaces xmlns:ec="http://www.w3.org/2001/10/xml-exc-c14n#" PrefixList="xs"/></ds:CanonicalizationMethod>'))
schema_case("inclusive_ns_in_transform", good.sub(%r{<ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"/>}, '<ds:Transform Algorithm="http://www.w3.org/2001/10/xml-exc-c14n#"><ec:InclusiveNamespaces xmlns:ec="http://www.w3.org/2001/10/xml-exc-c14n#" PrefixList="xs"/></ds:Transform>'))
schema_case("bad_datetime", good.sub(/IssueInstant="[^"]*"/, 'IssueInstant="2026-13-01T00:00:00Z"'))
schema_case("datetime_no_zone", good.sub(/IssueInstant="[^"]*"/, 'IssueInstant="2026-12-01T00:00:00"'))
schema_case("datetime_fraction_offset", good.sub(/IssueInstant="[^"]*"/, 'IssueInstant="2026-12-01T00:00:00.123+05:30"'))
schema_case("missing_version", good.sub(/ Version="2.0"/, ""))
schema_case("unknown_attr", good.sub("<samlp:Response ", '<samlp:Response Foo="1" '))
schema_case("foreign_attr", good.sub("<samlp:Response ", '<samlp:Response xmlns:f="urn:f" f:Foo="1" '))
schema_case("bad_id", good.sub(/ ID="_/, ' ID="1'))
schema_case("bool_yes", good.sub('xsi:type="xs:boolean">true<', 'xsi:type="xs:boolean">yes<'))
schema_case("xsi_unknown", good.sub('xsi:type="xs:boolean"', 'xsi:type="xs:frob"'))
schema_case("xsi_int", good.sub('xsi:type="xs:boolean">true<', 'xsi:type="xs:int">12<'))
schema_case("attr_value_elements", good.sub('xsi:type="xs:boolean">true</saml:AttributeValue>', '><x:y xmlns:x="urn:x"><z/></x:y></saml:AttributeValue>'))
schema_case("attr_value_string_with_elements", good.sub('xsi:type="xs:boolean">true</saml:AttributeValue>', 'xsi:type="xs:string"><x:y xmlns:x="urn:x"/></saml:AttributeValue>'))
schema_case("text_in_element_only", good.sub("<samlp:Status>", "<samlp:Status>junk"))
schema_case("status_missing", good.sub(%r{<samlp:Status>.*?</samlp:Status>}m, ""))
schema_case("issuer_after_status", good.sub(%r{(<saml:Issuer>[^<]*</saml:Issuer>)(\s*)(<samlp:Status>.*?</samlp:Status>)}m, "\\3\\2\\1"))
schema_case("extensions_assertion", good.sub("<samlp:Status>", "<samlp:Extensions><saml:Assertion/></samlp:Extensions><samlp:Status>"))
schema_case("extensions_foreign", good.sub("<samlp:Status>", "<samlp:Extensions><f:x xmlns:f=\"urn:f\"><saml:Assertion/></f:x></samlp:Extensions><samlp:Status>"))
schema_case("extensions_empty", good.sub("<samlp:Status>", "<samlp:Extensions/><samlp:Status>"))
schema_case("root_assertion", assertion(Nokogiri::XML(good)).to_xml)
schema_case("root_unknown", '<samlp:Request xmlns:samlp="urn:oasis:names:tc:SAML:2.0:protocol"/>')
schema_case("statement_abstract", good.sub("<saml:AuthnStatement", "<saml:Statement/><saml:AuthnStatement"))
schema_case("nil_attr_value", good.sub('xsi:type="xs:boolean">true</saml:AttributeValue>', 'xsi:nil="true"/>'))
schema_case("decision_bad", good.sub("<samlp:Status>", "<samlp:Status>").sub("<saml:AuthnStatement", '<saml:AuthzDecisionStatement Resource="r" Decision="Maybe"><saml:Action>a</saml:Action></saml:AuthzDecisionStatement><saml:AuthnStatement'))
schema_case("decision_ok", good.sub("<saml:AuthnStatement", '<saml:AuthzDecisionStatement Resource="r" Decision="Permit"><saml:Action>a</saml:Action></saml:AuthzDecisionStatement><saml:AuthnStatement'))
lr = SAML2::LogoutRequest.initiate(SAML2::IdentityProvider.new.tap { |i| i.single_logout_services << SAML2::Endpoint.new("http://idp/slo") }, SAML2::NameID.new(IDP_ENTITY), SAML2::NameID.new("user"), "_s1").to_s
schema_case("logout_request", lr)
schema_case("logout_request_bad", lr.sub("<saml:NameID", "<saml:Foo/><saml:NameID"))
lresp = SAML2::LogoutResponse.respond_to(SAML2::LogoutRequest.parse(lr), SAML2::IdentityProvider.new.tap { |i| i.single_logout_services << SAML2::Endpoint.new("http://idp/slo") }, SAML2::NameID.new(SP_ENTITY)).to_s
schema_case("logout_response", lresp)
md = SAML2::Entity.new.tap { |e| e.entity_id = IDP_ENTITY; idp = SAML2::IdentityProvider.new; idp.single_sign_on_services << SAML2::Endpoint.new("http://idp/sso", SAML2::Bindings::HTTPRedirect::URN); idp.keys << SAML2::KeyDescriptor.new(b64cert(IDP_CERT), SAML2::KeyDescriptor::Type::SIGNING); e.roles << idp }.to_xml.to_s
schema_case("metadata_synthetic", md, :metadata)
schema_case("metadata_no_role", md.sub(%r{<md:IDPSSODescriptor.*</md:IDPSSODescriptor>}m, ""), :metadata)
schema_case("metadata_fed_role", md.sub("<md:IDPSSODescriptor", '<md:RoleDescriptor xmlns:fed="http://docs.oasis-open.org/wsfed/federation/200706" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:type="fed:SecurityTokenServiceType" protocolSupportEnumeration="http://docs.oasis-open.org/wsfed/federation/200706"><fed:TokenTypesOffered><fed:TokenType Uri="urn:oasis:names:tc:SAML:2.0:assertion"/></fed:TokenTypesOffered><fed:PassiveRequestorEndpoint><wsa:EndpointReference xmlns:wsa="http://www.w3.org/2005/08/addressing"><wsa:Address>https://idp/adfs/ls/</wsa:Address></wsa:EndpointReference></fed:PassiveRequestorEndpoint></md:RoleDescriptor><md:IDPSSODescriptor'), :metadata)
schema_case("metadata_group", "<md:EntitiesDescriptor xmlns:md=\"urn:oasis:names:tc:SAML:2.0:metadata\">#{md.sub(/<\?xml[^>]*>/, "")}</md:EntitiesDescriptor>", :metadata)
schema_case("metadata_org", md.sub("</md:EntityDescriptor>", '<md:Organization><md:OrganizationName xml:lang="en">X</md:OrganizationName><md:OrganizationDisplayName xml:lang="en">X</md:OrganizationDisplayName><md:OrganizationURL xml:lang="en">http://x</md:OrganizationURL></md:Organization></md:EntityDescriptor>'), :metadata)
schema_case("metadata_org_nolang", md.sub("</md:EntityDescriptor>", '<md:Organization><md:OrganizationName>X</md:OrganizationName><md:OrganizationDisplayName xml:lang="en">X</md:OrganizationDisplayName><md:OrganizationURL xml:lang="en">http://x</md:OrganizationURL></md:Organization></md:EntityDescriptor>'), :metadata)
schema_case("metadata_bad_binding_attr", md.sub('Binding=', 'Bindingx='), :metadata)

File.write(ARGV[2] || "schema_cases.json", JSON.pretty_generate(SCHEMA))
File.write(ARGV[0] || "saml_cases.json", JSON.pretty_generate(CASES))
File.write(ARGV[1] || "c14n_cases.json", JSON.pretty_generate(C14N))
warn "#{CASES.size} saml cases, #{C14N.size} c14n cases"
