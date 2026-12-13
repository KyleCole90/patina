# frozen_string_literal: true

sa.enable_feature!(:site_admin_access_token_expiration)
key = DeveloperKey.default
key.update_columns(require_scopes: true, scopes: ["url:GET|/api/v1/courses", "url:GET|/api/v1/users"])
def scoped_token(user, key, state)
  user.access_tokens.create!(developer_key: key, purpose: "Seed", workflow_state: state, scopes: [key.scopes.first])
end

pending = scoped_token(user, key, "pending")
active = scoped_token(user, key, "active")
obsolete = scoped_token(user, key, "pending")
obsolete.update_columns(purpose: nil, scopes: ["removed"])
other, token_other = make_user(root, "Token Other")
other.update!(time_zone: "Eastern Time (US & Canada)")
ids.merge!(token_other_p: token_other.id, pending: pending.id, active: active.id, obsolete: obsolete.id, owner: user.id)
