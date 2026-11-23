# Runs under `rails runner` in the test env (rust/scripts/flags/differential.sh).
# Writes what Rails answers about feature flags, for the Rust tests in
# rust/crates/flags/tests to match.
#   defs OUT        feature_json of every definition (no database)
#   eval OUT SEED   builds random accounts, courses, users, and flags in
#                   canvas_test (committed), then records feature_enabled? and
#                   lookup_feature_flag&.state for every context and feature
#   clean           empties every table the way the spec harness does
require "json"
require Rails.root.join("spec/support/test_database_utils").to_s

class FlagJson
  include Api::V1::FeatureFlag
end

mode, out, seed = ARGV

def clean!
  conn = ActiveRecord::Base.connection
  probe = TestDatabaseUtils.send(:get_table_names, conn).map do |t|
    "SELECT #{conn.quote(t)} WHERE EXISTS (SELECT 1 FROM #{conn.quote_table_name(t)})"
  end
  dirty = conn.select_values(probe.join(" UNION ALL "))
  conn.transaction do
    conn.execute("SET LOCAL session_replication_role = replica")
    dirty.each { |t| conn.execute("DELETE FROM #{conn.quote_table_name(t)}") }
  end
  Account.ensure_dummy_root_account
  # the harness flushes Redis before each example; do the same so no cached
  # special-account id outlives the rows
  Rails.cache.clear
  LocalCache.reset
  MultiCache.reset
  Setting.reset_cache!
  Account.clear_special_account_cache!(force: true)
end

case mode
when "defs"
  defs = Feature.definitions.map do |name, fd|
    next { "name" => name, "disabled" => true } if fd.equal?(Feature::DISABLED_FEATURE)

    { "name" => name, "state" => fd.state, "json" => FlagJson.new.feature_json(fd, nil, nil) }
  end
  File.write(out, JSON.pretty_generate(defs))
when "eval"
  rng = Random.new(Integer(seed))
  clean!
  site_admin = Account.site_admin
  Account.default
  accounts = [site_admin]
  3.times do |i|
    root = Account.create!(name: "root #{i}")
    sub1 = root.sub_accounts.create!(name: "sub1 #{i}", root_account: root)
    sub2 = sub1.sub_accounts.create!(name: "sub2 #{i}", root_account: root)
    sub3 = root.sub_accounts.create!(name: "sub3 #{i}", root_account: root)
    settings = {}
    settings[:provision] = { "lti" => "https://lti.example" } if rng.rand < 0.5
    settings[:docviewer_enable_iwork_files] = true if rng.rand < 0.5
    settings[:enable_usage_metrics] = true if rng.rand < 0.5
    root.settings = root.settings.merge(settings)
    root.save!
    accounts.push(root, sub1, sub2, sub3)
  end
  courses = accounts.drop(1).each_slice(4).flat_map do |(root, _sub1, sub2, sub3)|
    [root, sub2, sub3].map { |a| Course.create!(account: a, root_account: root, name: "c#{a.id}") }
  end
  users = Array.new(3) { |i| User.create!(name: "u#{i}") }
  contexts = accounts + courses + users

  live = Feature.definitions.values.reject { |fd| fd.equal?(Feature::DISABLED_FEATURE) }
  # crowd the flags onto a few features so they stack up the chains
  pool = live.sample(60, random: rng)
  flags = 0
  400.times do
    fd = pool.sample(random: rng)
    ctx = contexts.select { |c| fd.applies_to_object(c) }.sample(random: rng)
    next unless ctx

    states = ctx.is_a?(Account) ? %w[off on allowed allowed_on] : %w[off on]
    flag = ctx.feature_flags.find_or_initialize_by(feature: fd.feature)
    flag.state = states.sample(random: rng)
    flags += 1 if flag.save
  end

  Rails.cache.clear
  answers = []
  contexts.each_with_index do |c, i|
    live.each do |fd|
      fresh = c.class.find(c.id)
      answer = begin
        [fresh.feature_enabled?(fd.feature), fresh.lookup_feature_flag(fd.feature)&.state]
      rescue => e
        ["error", e.class.name]
      end
      answers << [i, fd.feature, *answer]
    end
  end
  File.write(out,
             JSON.generate({
                             seed: Integer(seed),
                             flags:,
                             site_admin_id: site_admin.id,
                             contexts: contexts.map { |c| [c.class.name, c.id] },
                             answers:
                           }))
when "clean"
  clean!
else
  abort "usage: fixture.rb defs OUT | eval OUT SEED | clean"
end
