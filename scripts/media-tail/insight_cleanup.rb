# frozen_string_literal: true
# Undo insight_setup.rb's feature flag.
Account.default.disable_feature!(:discussion_insights)
