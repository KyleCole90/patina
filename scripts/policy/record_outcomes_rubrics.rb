# Runs under `rails runner` after world_outcomes_rubrics.rb.
# Records Rails' answers into canvas_policy_outcomes_rubrics for the Rust differential test.

StudentViewEnrollment

MODELS = [
  LearningOutcome,
  Rubric,
  RubricAssociation,
  LiveAssessments::Assessment,
  LiveAssessments::Result
].freeze

R = Random.new(Integer(ENV.fetch("POLICY_SEED", "4242")))
conn = ActiveRecord::Base.connection

def insert(conn, table, rows)
  rows.each_slice(1000) do |slice|
    values = slice.map { |r| "(#{r.map { |v| conn.quote(v) }.join(",")})" }.join(",")
    conn.execute("INSERT INTO public.#{table} VALUES #{values}")
  end
end

def text_array(list) = "{#{list.map { |r| %("#{r}") }.join(",")}}"

flags = RoleOverride.permissions.values.filter_map { |d| d[:account_allows]&.source_location }.flat_map do |file, line|
  File.readlines(file)[line - 1].scan(/feature_(?:enabled|allowed)\?\(:(\w+)\)|exists\?\(:(\w+)\)/).flatten.compact
end
flags = (flags + %w[
  course_navigation_and_feature_options_permissions
  allow_limited_access_for_students
  horizon_course_setting
]).uniq.sort

insert(conn, "policy_features", Account.order(:id).to_a.product(flags).map do |a, f|
  known = Feature.exists?(f)
  [a.id, f, known && a.feature_enabled?(f), known && a.feature_allowed?(f), known]
end)

users = [nil] + User.order(:id).to_a

MODELS.each do |model|
  rights = model.policy.available_rights.map(&:to_s).sort
  insert(conn, "policy_rights", rights.map { |r| [model.name, r] })

  answers = []
  singles = []
  started = Time.now
  model.order(:id).pluck(:id).each do |id|
    users.each do |user|
      u = user ? User.find(user.id) : nil
      AdheresToPolicy::Cache.clear
      RequestCache.clear if defined?(RequestCache)
      obj = model.find(id)
      granted = obj.rights_status(u).select { |_, v| v }.keys.map(&:to_s).sort
      answers << [model.name, id, u&.id || 0, text_array(granted)]

      rights.sample(2, random: R).each do |right|
        AdheresToPolicy::Cache.clear
        RequestCache.clear if defined?(RequestCache)
        one = model.find(id).grants_right?(u && User.find(u.id), right.to_sym)
        singles << [model.name, id, u&.id || 0, right, one]
      end
    end
  end

  insert(conn, "policy_answers", answers)
  insert(conn, "policy_single", singles)
  puts "#{model.name}: #{answers.size} pairs x #{rights.size} rights = #{answers.size * rights.size} triples (#{(Time.now - started).round}s)"
end
