# Per-group metrics: actions, requests, spec files, views, models, tables, lines of Ruby, dependencies.
require "set"; require_relative "groups"
def loc(f) = !File.exist?(f) ? 0 : ENV["CODE"] ? File.foreach(f).count { |l| l !~ /\A\s*(#|\z)/ } : File.foreach(f).count
def camel(s) = s.split("/").map { |p| p.split("_").map(&:capitalize).join }.join("::")
suite = File.readlines("#{W}/suite_files.tsv", chomp: true).to_h { |l| f, n = l.split("\t"); [f, n.to_i] }
fa = Marshal.load(File.binread("#{W}/file_actions.bin"))
acts = File.readlines("#{W}/actions.tsv", chomp: true).drop(1).map { _1.split("\t") }

SHARED_MODELS = %w[Course User Account Enrollment StudentEnrollment TeacherEnrollment TaEnrollment ObserverEnrollment
  DesignerEnrollment Pseudonym Role RoleOverride AccountUser CourseSection EnrollmentTerm ContentTag Attachment Folder
  FeatureFlag Setting AccessToken Progress UserAccountAssociation Assignment Submission Group GroupMembership
  BrandConfig CommunicationChannel]
SHARED_API = %w[json course user enrollment section attachment assignment submission avatar locked_for]
# models by convention from app/models
model_files = {}
Dir.chdir(ROOT) { Dir["app/models/**/*.rb"].each { |f| model_files[camel(f.delete_prefix("app/models/").delete_suffix(".rb"))] = f } }
tables = {}
File.foreach("#{W}/models.tsv", chomp: true) { |l| k, t, _ = l.split("\t"); tables[k] = t }
def model_loc(name, file)
  base = File.join(ROOT, file)
  dir = base.delete_suffix(".rb")
  loc(base) + (File.directory?(dir) ? Dir["#{dir}/**/*.rb"].sum { loc(_1) } : 0)
end

info = Hash.new { |h, k| h[k] = { ctrls: Set.new, acts: [], n: 0, files: Set.new, views: Set.new, mrefs: Hash.new(0), apis: Set.new } }
acts.each do |m, t, c, a, n, nf, _|
  g = group_of(c, a); i = info[g]
  i[:ctrls] << c; i[:acts] << [m, t, c, a, n.to_i, nf.to_i]; i[:n] += n.to_i
end
CTRL_OWNER = acts.group_by { _1[2] }.transform_values { |as| as.map { group_of(_1[2], _1[3]) }.tally.max_by { _2 }[0] }
fa.each { |f, h| h.each_key { |(m, t, c, a)| info[group_of(c, a)][:files] << f } }

# views: action templates for non-API routes, then partials by closure
def partials_in(file, ctrl_dir)
  src = File.read(file) rescue ""
  src.scan(/render\s*\(?\s*(?:partial:\s*|:partial\s*=>\s*)?["']([\w\/]+)["']/).flatten.map do |p|
    dir, base = p.include?("/") ? [File.dirname(p), File.basename(p)] : [ctrl_dir, p]
    Dir["#{ROOT}/app/views/#{dir}/_#{base}.html.erb"].first
  end.compact
end
info.each do |g, i|
  queue = []
  i[:acts].each do |m, t, c, a, *_|
    next if t.start_with?("/api/")
    queue.concat(Dir["#{ROOT}/app/views/#{c}/#{a}.html.erb"])
  end
  seen = Set.new
  until queue.empty?
    f = queue.shift; next if seen.include?(f) || f.include?("/layouts/"); seen << f
    queue.concat(partials_in(f, f.sub("#{ROOT}/app/views/", "").then { File.dirname(_1) }))
  end
  i[:views] = seen
  i[:ctrls].select { CTRL_OWNER[_1] == g }.each do |c|
    f = "#{ROOT}/app/controllers/#{c}_controller.rb"; next unless File.exist?(f)
    src = File.read(f)
    src.scan(/\b([A-Z][A-Za-z]+(?:::[A-Z][A-Za-z]+)*)\b/).flatten.each { |k| i[:mrefs][k] += 1 if model_files[k] }
    src.scan(/include\s+Api::V1::(\w+(?:::\w+)*)/).flatten.each { |k| i[:apis] << k.gsub("::", "/").gsub(/([a-z])([A-Z])/, '\1_\2').downcase }
  end
end
# ownership of non-shared models and api serializers: group with most refs
owner = {}
model_files.each_key do |k|
  next if SHARED_MODELS.include?(k)
  a, b = info.map { |g, i| [g, i[:mrefs][k]] }.sort_by { -_2 }.first(2)
  owner[k] = a[0] if a[1] >= 2 && a[1] > (b ? b[1] : 0)
end
api_owner = {}
info.each { |g, i| i[:apis].each { |a| api_owner[a] ||= g unless SHARED_API.include?(a) } }

rows = {}
info.each do |g, i|
  ctrl_loc = i[:ctrls].select { CTRL_OWNER[_1] == g }.sum { loc("#{ROOT}/app/controllers/#{_1}_controller.rb") }
  view_loc = i[:views].sum { loc(_1) }
  owned = owner.select { _2 == g }.keys
  model_loc = owned.sum { model_loc(_1, model_files[_1]) }
  api_loc = api_owner.select { _2 == g }.keys.sum { loc("#{ROOT}/lib/api/v1/#{_1}.rb") }
  deps = Hash.new(0)
  i[:mrefs].each { |k, n| o = owner[k]; deps[o] += n if o && o != g }
  i[:apis].each { |a| o = api_owner[a]; deps[o] += 3 if o && o != g }
  top = i[:mrefs].sort_by { -_2 }.first(10).map(&:first)
  rows[g] = { acts: i[:acts].size, n: i[:n], ctrls: i[:ctrls].to_a, files: i[:files].size, views: i[:views].map { _1.sub("#{ROOT}/app/views/", "") }.sort,
              ctrl_loc:, view_loc:, model_loc:, api_loc:, total: ctrl_loc + view_loc + model_loc + api_loc,
              owned:, top:, tables: top.map { tables[_1] || _1.gsub("::", "").gsub(/([a-z])([A-Z])/, '\1_\2').downcase + "s" }.uniq,
              deps: deps.select { _2 >= 2 }.sort_by { -_2 }.map(&:first) }
end
# spec files mostly dependent: group with most non-chrome requests
primary = Hash.new { |h, k| h[k] = [] }
fa.each do |f, h|
  t = Hash.new(0); h.each { |(m, p, c, a), n| g = group_of(c, a); t[g] += n unless g == "chrome" }
  g = t.max_by { _2 }&.first || "chrome"; primary[g] << f
end
file_groups = fa.to_h { |f, h| [f, h.keys.map { |(m, p, c, a)| group_of(c, a) }.to_set] }
Marshal.dump({ rows:, primary: primary.dup.tap { _1.default_proc = nil }, file_groups:, suite:, model_files:, tables: }, File.open("#{W}/analysis.bin", "wb"))
referenced = info.values.flat_map { _1[:mrefs].keys }.uniq - SHARED_MODELS
pool = referenced - owner.keys
pool_loc = pool.sum { model_loc(_1, model_files[_1]) }
shared_models_loc = SHARED_MODELS.sum { model_files[_1] ? model_loc(_1, model_files[_1]) : 0 }
shared_api_loc = SHARED_API.sum { loc("#{ROOT}/lib/api/v1/#{_1}.rb") } + loc("#{ROOT}/lib/api.rb") + Dir["#{ROOT}/lib/api/html/*.rb"].sum { loc(_1) }
layout_loc = Dir["#{ROOT}/app/views/{layouts,shared}/**/*.erb"].sum { loc(_1) }
app_ctrl = loc("#{ROOT}/app/controllers/application_controller.rb") + Dir["#{ROOT}/app/controllers/concerns/**/*.rb"].sum { loc(_1) }
helpers = Dir["#{ROOT}/app/helpers/**/*.rb"].sum { loc(_1) }
graphql = Dir["#{ROOT}/app/graphql/**/*.rb"].sum { loc(_1) }
$stderr.puts({ pool: pool.size, pool_loc:, shared_models_loc:, shared_api_loc:, layout_loc:, app_ctrl:, helpers:, graphql: }.inspect)
rows.sort_by { -_2[:total] }.each do |g, r|
  ex = primary[g].sum { suite[_1].to_i }
  puts [g, r[:acts], r[:n], r[:files], primary[g].size, ex, r[:ctrl_loc], r[:view_loc], r[:model_loc], r[:api_loc], r[:total], r[:deps].first(6).join(",")].join("\t")
end
