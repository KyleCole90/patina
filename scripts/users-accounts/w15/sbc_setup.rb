# frozen_string_literal: true
# Logged-out shared_brand_configs writes with no site admin account yet.
require_relative "_reset"
root = Account.default
bc = BrandConfig.create!(variables: { "ic-brand-primary" => "#321" })
sbc = root.shared_brand_configs.create!(name: "before", brand_config_md5: bc.md5)
puts({ root: root.id, sbc: sbc.id, md5: bc.md5, site_admins: Account.where(name: "Site Admin").count }.to_json)
