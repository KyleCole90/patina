# frozen_string_literal: true
ARGV[0].split(",").map(&:to_i).each do |cid|
  rows = ContextModuleProgression.joins(:context_module).where(context_modules: { context_id: cid })
                                 .order("context_modules.position").map do |p|
    { mod: p.context_module.name, wf: p.workflow_state, reqs: p.requirements_met.map { |r| r.except(:id, "id") }, incomplete: p.incomplete_requirements,
      current: p.current, evaluated: !p.evaluated_at.nil?, completed: !p.completed_at.nil? }
  end
  puts({ course: cid, rows: }.to_json)
end
