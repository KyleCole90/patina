# frozen_string_literal: true
# w13 brand gate with the new login UI on (sign_in_page_spec)
load Rails.root.join("rust/scripts/users-accounts/w13_brand_setup.rb").to_s
Account.default.enable_feature!(:login_registration_ui_identity)
