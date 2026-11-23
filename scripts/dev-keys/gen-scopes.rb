# Runs under `rails runner` (test env). Writes the data the dev-keys routes
# serve from TokenScopes, which Rails derives from its route table at boot:
# `named_scopes` as `/api/v1/accounts/:id/scopes` renders it, and each of
# `all_scopes` with the Psych line `serialize :scopes` writes for it.
# Rerun after config/routes.rb changes: rust/scripts/dev-keys/gen-scopes.sh
require "json"
out = ARGV.fetch(0)
items = TokenScopes.all_scopes.to_h do |s|
  yaml = [s].to_yaml
  raise "unexpected YAML for #{s.inspect}: #{yaml.inspect}" unless yaml.start_with?("---\n- ") && yaml.count("\n") == 2

  [s, yaml.delete_prefix("---\n- ").chomp]
end
# one entry per line, so a regeneration diffs by route
lines = TokenScopes.named_scopes.map { |s| "  #{JSON.generate(s)}" }
all = items.map { |k, v| "  #{JSON.generate(k)}: #{JSON.generate(v)}" }
File.write(out, "{\"named_scopes\": [\n#{lines.join(",\n")}\n],\n\"all_scopes\": {\n#{all.join(",\n")}\n}}\n")
puts "#{TokenScopes.named_scopes.size} named, #{items.size} all"
