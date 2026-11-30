# frozen_string_literal: true
require "json"
sa = Account.where(name: "Site Admin").first
puts({ accounts: Account.order(:id).pluck(:name, :workflow_state, :parent_account_id),
       site_admin: sa && { terms: sa.enrollment_terms.pluck(:name, :workflow_state), roles: Role.where(root_account_id: sa.id).order(:name).pluck(:name, :base_role_type, :workflow_state),
                           providers: sa.authentication_providers.pluck(:auth_type, :workflow_state, :position),
                           setting: Setting.get("site_admin_account_id", nil) == sa.id.to_s },
       sbc: SharedBrandConfig.order(:id).pluck(:name, :brand_config_md5) }.to_json)
