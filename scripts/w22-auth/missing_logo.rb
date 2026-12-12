# frozen_string_literal: true

brand = BrandConfig.create!(variables: { "ic-brand-Login-logo" => "custom/logo.svg" })
root.update!(brand_config_md5: brand.md5)
