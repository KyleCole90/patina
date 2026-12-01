# frozen_string_literal: true
require_relative "../common_verify"
fx = JSON.parse(ENV.fetch("FIXTURES"))
state = fx.to_h do |side, ids|
  asg = Assignment.find(ids["asg"])
  page = WikiPage.find(ids["page"])
  ovs = AssignmentOverride.where(assignment_id: asg.id).or(AssignmentOverride.where(wiki_page_id: page.id))
                          .or(AssignmentOverride.where(discussion_topic_id: ids["topic"])).order(:id).to_a
  names = ids.to_h { |k, v| [v, "<#{k}>"] }
  ovs.each_with_index { |o, i| names[o.id] ||= "<ov#{i}>" }
  [side, { page: page.versions.order(:number).map { |v| [v.number, norm_version(v.yaml, names)] },
           asg: asg.versions.order(:number).map { |v| [v.number, norm_version(v.yaml, names)] },
           ovs: ovs.map { |o| [o.assignment_version, o.versions.order(:number).map { |v| [v.number, norm_version(v.yaml, names)] }] } }]
end
pick = ->(kind) { state.transform_values { |x| [x[:page].map { |n, h| [n, h[kind]] }, x[:asg].map { |n, h| [n, h[kind]] }, x[:ovs].map { |av, vs| [av, vs.map { |n, h| [n, h[kind]] }] }] } }
%i[parsed raw].each { |k| puts "#{k.upcase}_#{pick.call(k)["rails"] == pick.call(k)["rust"] ? "SAME" : "DIFF"}" }
puts JSON.pretty_generate(state) unless pick.call(:raw)["rails"] == pick.call(:raw)["rust"]
puts(pick.call(:parsed)["rails"] == pick.call(:parsed)["rust"] ? "STATE_OK" : "STATE_DIFF")
