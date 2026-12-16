# Run after graphql/exec/setup.rb with its fixture path as ARGV[0].
seed = JSON.parse(File.read(ARGV.fetch(0)))
account = Account.default
user = User.find(seed.fetch("teacher_id"))
scopes = ["url:GET|/api/v1/courses"]
key = account.developer_keys.create!(require_scopes: true, scopes:, name: "Scoped Key")
binding = key.developer_key_account_bindings.find_or_initialize_by(account:)
binding.update!(workflow_state: "on")
token = AccessToken.create!(user:, developer_key: key, scopes:)
seed["scoped_token"] = token.full_token
File.write(ARGV.fetch(0), JSON.generate(seed))

token.scopes = TokenScopes.all_scopes.grep(/^url:POST\|/)
patterns = token.url_scopes_for_method("POST") + AccessToken.always_allowed_scopes
%w[/api/graphql /api/graphql.json].each do |path|
  raise "Scope now permits #{path}" if patterns.any? { |pattern| pattern.match?(path) }
end
