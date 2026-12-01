# frozen_string_literal: true
require_relative "../common_verify"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.to_h do |side, ids|
  names = ids.to_h { |k, v| [v, "<#{k}>"] }
  rows = Assignment.where(context_id: ids["course"], context_type: "Course").order(:id).to_a
  pages = WikiPage.where(context_id: ids["course"], context_type: "Course").order(:id).to_a
  rows.each_with_index { |a, i| names[a.id] ||= "<asg#{i}>" }
  pages.each_with_index { |p, i| names[p.id] ||= "<page#{i}>" }
  Wiki.where(id: pages.map(&:wiki_id)).each { |w| names[w.id] ||= "<wiki>" }
  WikiPageLookup.where(wiki_page_id: pages.map(&:id)).order(:id).each_with_index { |l, i| names[l.id] ||= "<lookup#{i}>" }
  names[ids["course"]] = "<course>"
  names[Account.default.id] = "<root>"
  vs = (rows + pages).map do |r|
    [names[r.id], r.class.name, r.versions.reorder(:number).map { |v| [v.number, norm_version(v.yaml.gsub(/\/courses\/\d+\//, "/courses/C/"), names)] }]
  end
  [side, vs]
end
blocks = ->(raw) { raw.gsub(/ !ruby\/object:ActiveSupport::TimeZone\n\s+name: Etc\/UTC\n/, "\n").lines.slice_before { |l| l =~ /^\S/ }.map(&:join).sort }
parsed = state.transform_values { |rs| rs.map { |n, c, vs| [n, c, vs.map { |num, h| [num, h[:parsed]] }] } }
# WikiPage versions come from the pages area's encoder, which writes no Psych
# anchors (pages/json.rs encode_version_yaml); they are compared parsed only
sorted = state.transform_values { |rs| rs.reject { |_, c, _| c == "WikiPage" }.map { |n, c, vs| [n, c, vs.map { |num, h| [num, blocks.call(h[:raw])] }] } }
puts "PARSED_#{parsed["rails"] == parsed["rust"] ? "SAME" : "DIFF"}"
puts "RAW_SORTED_#{sorted["rails"] == sorted["rust"] ? "SAME" : "DIFF"}"
parsed["rails"].zip(parsed["rust"]).each do |a, b|
  next if a == b
  puts "-- #{a[0]} #{a[1]}: rails #{a[2].size} versions, rust #{b ? b[2].size : "missing"} (#{b&.first})"
  a[2].zip(b ? b[2] : []).each do |(na, ya), vb|
    next if vb && [na, ya] == vb
    x = eval(ya) rescue {}
    y = vb ? (eval(vb[1]) rescue {}) : {}
    keys = (x.keys | y.keys).reject { |k| x[k] == y[k] }
    puts "   v#{na}: " + keys.map { |k| "#{k} rails=#{x[k].inspect[0, 60]} rust=#{y[k].inspect[0, 60]}" }.join(" | ")
  end
end
puts(parsed["rails"] == parsed["rust"] && sorted["rails"] == sorted["rust"] ? "STATE_OK" : "STATE_DIFF")
