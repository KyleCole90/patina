# frozen_string_literal: true

brand = BrandConfig.create!(variables: { "ic-brand-Login-logo" => "login/canvas-logo@2x.png" })
root.update!(brand_config_md5: brand.md5)
