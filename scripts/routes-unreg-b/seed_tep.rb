# frozen_string_literal: true

# Appended to seed.rb for the b2 set: turns on temporary enrollments, which
# the inbox search ports refuse to serve.
root.enable_feature!(:temporary_enrollments)
puts OUT.to_json
