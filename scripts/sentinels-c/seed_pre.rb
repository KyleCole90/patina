# frozen_string_literal: true

# Cat'ed ahead of sentinels-b/seed.rb: remembers what the seed prints so
# seed_extra.rb can add its ids to the seed's JSON line.
$seed_lines = []
def puts(*args)
  args.each { |a| $seed_lines << a.to_s }
  $stdout.puts(*args)
end
