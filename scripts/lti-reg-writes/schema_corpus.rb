# Instances and the errors json_schemer gives them, for schema.rs's test.
# rails runner; prints a JSON array.
base = {
  "title" => "T", "description" => "D", "target_link_uri" => "http://t", "oidc_initiation_url" => "http://o",
  "scopes" => ["https://purl.imsglobal.org/spec/lti-ags/scope/score"],
  "extensions" => [{ "platform" => "canvas.instructure.com", "privacy_level" => "public",
                     "settings" => { "placements" => [{ "placement" => "course_navigation", "message_type" => "LtiResourceLinkRequest" }] } }],
}
internal = {
  "title" => "T", "target_link_uri" => "http://t", "oidc_initiation_url" => "http://o", "redirect_uris" => ["http://r"],
  "scopes" => [], "placements" => [{ "placement" => "course_navigation" }], "launch_settings" => {},
}
d = ->(h, *path, v) { x = h.deep_dup; *init, last = path; t = init.inject(x) { |a, k| a[k] }; v == :del ? t.delete(last) : t[last] = v; x }
lc = {
  "valid" => base,
  "empty" => {},
  "not_hash" => [1, 2],
  "string" => "abc",
  "missing_title" => d.(base, "title", :del),
  "nil_title" => d.(base, "title", nil),
  "num_title" => d.(base, "title", 5),
  "bad_scope" => d.(base, "scopes", ["nope", 3]),
  "scopes_str" => d.(base, "scopes", "x"),
  "ext_hash" => d.(base, "extensions", { "a" => 1 }),
  "ext_items" => d.(base, "extensions", [5, {}, { "platform" => 3, "settings" => {} }]),
  "ext_privacy" => d.(base, "extensions", 0, "privacy_level", "bogus"),
  "placement_bad" => d.(base, "extensions", 0, "settings", "placements", [{ "placement" => "nope", "enabled" => 3, "selection_height" => true, "windowTarget" => nil, "display_type" => "x" }]),
  "placement_missing" => d.(base, "extensions", 0, "settings", "placements", [{}, "x"]),
  "sts_long" => d.(base, "extensions", 0, "settings", "placements", [{ "placement" => "submission_type_selection", "description" => "a" * 256, "require_resource_selection" => "yes" }]),
  "acct_nav" => d.(base, "extensions", 0, "settings", "placements", [{ "placement" => "account_navigation", "root_account_only" => "x", "default" => 1 }]),
  "custom_fields_num" => d.(base, "custom_fields", 5),
  "custom_fields_str" => d.(base, "custom_fields", "a=b"),
  "public_jwk_str" => d.(base, "public_jwk", "x"),
  "msg_settings" => d.(base, "extensions", 0, "settings", "message_settings", [{ "type" => "bogus" }, { "type" => "LtiEulaRequest", "enabled" => "y", "custom_fields" => { "a" => 1 } }]),
  "settings_missing" => d.(base, "extensions", 0, "settings", :del),
  "falsy_array" => d.(base, "scopes", [false, nil, "x"]),
  "slash_key" => d.(base, "extensions", 0, "settings", "placements", [{ "placement" => "course_navigation", "a/b~c" => 1, "text" => 1 }]),
}
intl = {
  "valid" => internal,
  "empty" => {},
  "redirect_empty" => d.(internal, "redirect_uris", []),
  "redirect_num" => d.(internal, "redirect_uris", [1]),
  "launch_settings_bad" => d.(internal, "launch_settings", { "text" => 3, "visibility" => "x", "message_settings" => "x" }),
  "privacy" => d.(internal, "privacy_level", 1),
  "placements_obj" => d.(internal, "placements", { "a" => 1 }),
}
ov = {
  "valid" => { "title" => "x", "disabled_placements" => ["course_navigation"], "placements" => { "course_navigation" => { "text" => "a" } } },
  "bad_placement_key" => { "placements" => { "nope" => {}, "course_navigation" => { "default" => "x", "launch_height" => "1" } } },
  "bad_scopes" => { "disabled_scopes" => ["x"], "disabled_placements" => "y", "privacy_level" => "z" },
  "types" => { "title" => 1, "custom_fields" => [], "message_settings" => [{}] },
  "nil_inside" => { "title" => nil, "placements" => { "course_navigation" => nil } },
}
out = []
[["lti_configuration", Schemas::LtiConfiguration, lc], ["internal", Schemas::InternalLtiConfiguration, intl], ["overlay", Schemas::Lti::Overlay, ov]].each do |name, klass, cases|
  cases.each do |cname, inst|
    [true, false].each do |allow_nil|
      out << { "name" => "#{name}/#{cname}/#{allow_nil}", "schema" => name, "allow_nil" => allow_nil, "instance" => inst, "errors" => klass.validation_errors(inst.deep_dup, allow_nil:) }
    end
  end
end
puts JSON.generate(out)
