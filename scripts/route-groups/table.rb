require_relative "groups"
d = Marshal.load(File.binread("#{W}/analysis.bin")); c = Marshal.load(File.binread("#{W}/code.bin")); suite = d[:suite]
puts "| Group | Actions | Requests | Files touching | Primary files / examples | Views | Ruby+ERB lines raw (code) | Depends on |"
puts "|---|---|---|---|---|---|---|---|"
d[:rows].sort_by { -_2[:total] }.each do |g, r|
  pf = d[:primary][g] || []
  puts "| #{g} | #{r[:acts]} | #{r[:n]} | #{r[:files]} | #{pf.size} / #{pf.sum { suite[_1].to_i }} | #{r[:views].size} | #{r[:total]} (#{c[:rows][g][:total]}) | #{r[:deps].first(4).join(", ").then { _1.empty? ? "shared only" : _1 }} |"
end
