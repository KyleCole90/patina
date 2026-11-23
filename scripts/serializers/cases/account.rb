# account_json as AccountsController#index/#show/#sub_accounts call it, and
# the read_only form #show gives viewers who may only read the account.
ACCOUNT_INCLUDES = [[], [], %w[course_count sub_account_count], %w[horizon_account], %w[lti_guid site_admin],
                    %w[registration_settings]].freeze

kind("account") do |c|
  admins = AccountUser.distinct.pluck(:user_id)
  users = User.order(:id).pluck(:id)
  Account.order(:id).each do |account|
    (sample(admins, 4) + sample(users, 2) + [nil]).uniq.each do |viewer_id|
      includes = ACCOUNT_INCLUDES[R.rand(ACCOUNT_INCLUDES.size)]
      read_only = R.rand < 0.25
      c.emit(viewer_id, { account: account.id, includes:, read_only: }) do |host, viewer|
        host.send(:account_json, Account.find(account.id), viewer, nil, includes, read_only:)
      end
    end
  end
end
