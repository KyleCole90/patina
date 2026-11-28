# frozen_string_literal: true
account = Account.default
%i[default_assignment_tool_url default_assignment_tool_name default_assignment_tool_button_text].each { |k| account.settings.delete(k) }
account.save!
