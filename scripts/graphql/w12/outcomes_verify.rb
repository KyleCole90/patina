# frozen_string_literal: true
# DB parity for the outcome mutation twins: rails side vs rust side.
require "json"
setup = JSON.parse(File.read(ARGV[0]))

def state(e)
  since = Time.parse(e["since"])
  course = Course.find(e["course_id"])
  sub = Account.find(e["sub_id"])
  outs = LearningOutcome.where(context: [course, sub]).order(:short_description, :id).map do |o|
    [o.short_description, o.display_name, o.description, o.read_attribute_before_type_cast("data"),
     o.calculation_method, o.calculation_int, o.workflow_state, o.context_code.sub(/\d+$/, "N"),
     o.root_account_ids, o.updated_at > since]
  end
  groups = LearningOutcomeGroup.where(context: [course, sub]).order(:title, :id).map do |g|
    [g.title, g.description, g.vendor_guid, g.workflow_state, g.parent_outcome_group&.title,
     g.root_learning_outcome_group_id.nil?, g.root_account_id, g.updated_at > since]
  end
  tags = ContentTag.where(context: [course, sub], tag_type: "learning_outcome_association").order(:title, :id).map do |t|
    [t.title, t.content&.short_description, t.associated_asset&.title, t.workflow_state,
     t.context_code.sub(/\d+$/, "N"), t.comments, t.root_account_id, t.updated_at > since]
  end
  fds = OutcomeFriendlyDescription.where(context: [course, sub]).order(:description, :id).map do |f|
    [f.learning_outcome.short_description, f.description, f.workflow_state, f.root_account_id, f.updated_at > since]
  end
  { outs:, groups:, tags:, fds:, course_touched: course.updated_at > since, sub_touched: sub.updated_at > since }
end

def side_free(x)
  case x
  when Hash then x.transform_values { |v| side_free(v) }
  when Array then x.map { |v| side_free(v) }
  when String then x.sub(/\A(OC|OC sub) [ru]\z/, '\\1 <side>')
  else x
  end
end

def canon(st)
  side_free(st).transform_values { |v| v.is_a?(Array) ? v.sort_by(&:inspect) : v }
end

r = canon(state(setup["rails"]))
u = canon(state(setup["rust"]))
bad = 0
r.each_key do |k|
  if r[k] == u[k]
    puts "DB OK   #{k} (#{Array(r[k]).size})"
  else
    bad += 1
    puts "DB DIFF #{k}"
    puts "  rails: #{r[k].inspect}"
    puts "  rust : #{u[k].inspect}"
  end
end
puts "DB SUMMARY: #{bad} diffs"
exit(bad.zero? ? 0 : 1)
