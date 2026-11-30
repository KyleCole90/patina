# frozen_string_literal: true
# fsv_logout.rb USER_ID: the user logs out elsewhere now.
User.find(ARGV[0].to_i).update_columns(last_logged_out: Time.now.utc)
