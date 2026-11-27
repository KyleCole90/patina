# frozen_string_literal: true
ARGV[0].split(",").map(&:to_i).each do |cid|
  rows = ContextModuleProgression.joins(:context_module).where(context_modules: { context_id: cid })
                                 .order("context_modules.position", :user_id).map do |p|
    { mod: p.context_module.name, user: p.user.name.sub(/ \d+$/, ""), wf: p.workflow_state, lock: p.lock_version,
      reqs: p.requirements_met, incomplete: p.incomplete_requirements, current: p.current, evaluated: !p.evaluated_at.nil? }
  end
  puts({ course: cid, rows: }.to_json)
end
