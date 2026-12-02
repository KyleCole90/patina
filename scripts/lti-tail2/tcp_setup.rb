# Gate 1 for the tool consumer profile's lti2_rereg capability: the flag on
# for the default account (tcp_cleanup.rb turns it back off).
require "json"
Account.default.enable_feature!(:lti2_rereg)
h = { root: Account.default.id }
puts JSON.generate({ "rails" => h, "rust" => h })
