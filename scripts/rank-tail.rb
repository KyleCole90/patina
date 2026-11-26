# Rank a checkpoint's proxied requests: ruby rank-tail.rb RUN_DIR OUT_DIR
require "set"
run, out = ARGV
fb = Hash.new(0); unreg = Hash.new(0); gql = Hash.new(0); specs = Hash.new { |h, k| h[k] = Set.new }
Dir["#{run}/rust-*.log"].each do |f|
  pending = Hash.new(0)
  File.foreach(f) do |l|
    l = l.gsub(/\e\[[0-9;]*m/, "")
    if l =~ /fallback="([^"]*)" method=(\w+) path="([^"]*)"/
      fb[$1] += 1; pending["#{$2} #{$3}"] += 1; @last = $1
    elsif l =~ /served="proxy" method=(\w+) path="([^"]*)".*example="([^"\[]*)/
      key = "#{$1} #{$2}"
      if pending[key] > 0 then pending[key] -= 1; specs[@last] << $3 if @last
      else unreg["#{$1} path=\"#{$2.sub(/\?.*/, '').gsub(%r{/\d+(?=/|\.|$)}, '/:id')}\""] += 1 end
    end
    gql[$1] += 1 if l.include?('served="proxy"') && l =~ /operationName="([^"]*)"/
  end
end
src = `grep -rnoE 'Fallback\\("[^"]+"' #{__dir__}/../crates`.lines.map { |x| p, r = x.split(':Fallback("', 2); [r.chomp.chomp('"'), p.split(":").first.sub(%r{.*crates/[^/]+/src/}, "").sub(%r{/[^/]*$}, "")] }.to_h
File.write("#{out}/fallbacks.txt", fb.sort_by { -_2 }.map { |r, c| format("%7d %s\n", c, r) }.join)
File.write("#{out}/fallbacks-by-area.tsv", fb.map { |r, c| [src[r] || "?", c, r] }.sort_by { |a, c, _| [a, -c] }.map { _1.join("\t") + "\n" }.join)
File.write("#{out}/fallback-specs.tsv", fb.sort_by { -_2 }.map { |r, c| "#{c}\t#{r}\t#{specs[r].to_a.first(8).join(' ')}\n" }.join)
File.write("#{out}/graphql-proxied.txt", gql.sort_by { -_2 }.map { |r, c| format("%7d %s\n", c, r) }.join)
File.write("#{out}/unregistered.txt", unreg.sort_by { -_2 }.map { |r, c| format("%7d %s\n", c, r) }.join)
puts "fallbacks #{fb.values.sum} (#{fb.size} reasons), unregistered #{unreg.values.sum}"
