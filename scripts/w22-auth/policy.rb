# frozen_string_literal: true

root.settings[:password_policy] = { max_repeats: 4, max_sequence: 4 }
root.save!
