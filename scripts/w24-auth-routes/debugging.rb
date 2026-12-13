# frozen_string_literal: true

sub = Account.create!(name: "Child", parent_account: sso)
ids[:sub] = sub.id
