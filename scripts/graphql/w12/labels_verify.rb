# frozen_string_literal: true
require "json"
setup = JSON.parse(File.read(ARGV[0]))
bad = 0
%w[u1_id u2_id].each do |k|
  r = User.find(setup["rails"][k]).read_attribute_before_type_cast("preferences")
  u = User.find(setup["rust"][k]).read_attribute_before_type_cast("preferences")
  if r == u
    puts "DB OK   #{k} preferences"
  else
    bad += 1
    puts "DB DIFF #{k}\n  rails: #{r.inspect}\n  rust : #{u.inspect}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)
