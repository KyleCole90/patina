# Dump the LTI JSON schemas json_schemer sees (deep-stringified keys; a
# Symbol value becomes {"$symbol": name}, which Type skips) and the
# meta-schema keyword order. Run with rails runner; prints JSON.
def plain(v)
  case v
  when Hash then v.each_with_object({}) { |(k, x), o| o[k.to_s] = plain(x) }
  when Array then v.map { plain(it) }
  when Symbol then { "$symbol" => v.to_s }
  else v
  end
end
order = JSONSchemer.schema({}).meta_schema.keyword_order.sort_by { |_, i| i }.map(&:first)
puts JSON.generate({
  "keyword_order" => order,
  "lti_configuration" => plain(Schemas::LtiConfiguration.schema),
  "internal_lti_configuration" => plain(Schemas::InternalLtiConfiguration.schema),
  "overlay" => plain(Schemas::Lti::Overlay.schema),
  "public_jwk" => plain(Schemas::Lti::PublicJwk.schema),
  "oidc_registration" => plain(Schemas::Lti::IMS::OidcRegistration.schema),
  "lti_tool_configuration" => plain(Schemas::Lti::IMS::LtiToolConfiguration.schema),
  "registration_overlay" => plain(Schemas::Lti::IMS::RegistrationOverlay.schema),
})
