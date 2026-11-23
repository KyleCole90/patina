# frozen_string_literal: true

# Generates YAML fixtures from real Canvas ActiveRecord serialized columns
# plus edge cases for canvas-core::yaml tests.
#
# Run inside the web container against slot 5's test DB:
#   docker compose run --rm -T -e RAILS_ENV=test -e DISABLE_SPRING=1 \
#     -e PARALLEL_INDEX=6 -e CANVAS_DATABASE_TEST=canvas_test_5 web \
#     bundle exec rails runner rust/crates/core/fixtures/generate_yaml.rb

require "json"
require "psych"
require "bigdecimal"
require "date"
require "ostruct"
require Rails.root.join("spec/support/test_database_utils").to_s

def describe_yaml(obj)
  case obj
  when NilClass
    ["nil"]
  when TrueClass
    ["bool", true]
  when FalseClass
    ["bool", false]
  when Integer
    ["int", obj.to_s]
  when Float
    if obj.nan?
      ["float", "nan"]
    elsif obj.infinite?
      ["float", obj > 0 ? "inf" : "-inf"]
    else
      ["float", obj.to_s]
    end
  when BigDecimal
    ["bigdecimal", obj._dump]
  when Symbol
    ["sym", obj.to_s]
  when String
    if obj.encoding == Encoding::ASCII_8BIT && !obj.ascii_only?
      ["binary", obj.unpack1("H*")]
    else
      ["str", obj.encode(Encoding::UTF_8)]
    end
  when DateTime
    t = obj.italy
    ["datetime", t.year, t.month, t.day, t.hour, t.min, t.sec, t.sec_fraction.numerator * 1_000_000_000 / t.sec_fraction.denominator, t.offset.zero?, (t.offset * 86_400).to_i]
  when Date
    ["date", obj.year, obj.month, obj.day]
  when ->(o) { o.class == Time }
    ["time", obj.year, obj.month, obj.day, obj.hour, obj.min, obj.sec, obj.nsec, obj.utc?, obj.utc_offset]
  when Array
    ["array", obj.map { |v| describe_yaml(v) }]
  when ActiveSupport::HashWithIndifferentAccess
    ["hwia", obj.map { |k, v| [describe_yaml(k), describe_yaml(v)] }]
  when Hash
    ["hash", obj.map { |k, v| [describe_yaml(k), describe_yaml(v)] }]
  else
    ivars = if obj.respond_to?(:encode_with)
      coder = Psych::Coder.new(nil)
      obj.encode_with(coder)
      if coder.type == :map
        coder.map.map { |k, v| [describe_yaml(k), describe_yaml(v)] }
      else
        raise "Unsupported coder type #{coder.type} for #{obj.class}"
      end
    else
      obj.instance_variables.map do |iv|
        [describe_yaml(iv.to_s.sub(/^@/, "")), describe_yaml(obj.instance_variable_get(iv))]
      end
    end
    ["object", obj.class.name, ivars]
  end
end

# Clean slot DB and seed real Canvas models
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
Rails.cache.clear
LocalCache.reset
MultiCache.reset
Setting.reset_cache!
Account.clear_special_account_cache!(force: true)

root = Account.default
root.settings = {
  restrict_student_past_view: { value: true, locked: false },
  restrict_student_future_view: { value: false, locked: true },
  lock_all_announcements: { value: true, locked: false },
  microsoft_sync_enabled: false,
  custom_label: "Zoë's School: 2025",
  note: "Line 1\nLine 2\n",
  empty_nested: {},
  tags: ["k-12", "higher_ed", "yes", "123"]
}
root.save!

course = Course.create!(
  account: root,
  root_account: root,
  name: "YAML Test Course",
  workflow_state: "available",
  settings: {
    allow_student_discussion_topics: true,
    allow_student_forum_attachments: false,
    hide_final_grades: true,
    home_page_announcement_limit: 3,
    grading_standard_enabled: true,
    syllabus_course_summary: true,
    course_pace_enabled: false,
    custom_note: "Welcome!\nPlease read the syllabus."
  },
  tab_configuration: [
    { id: 0, hidden: false },
    { id: 1, hidden: true },
    { id: "context_external_tool_42", hidden: false }
  ]
)

user = User.create!(
  name: "Test User",
  preferences: {
    dashboard_view: "cards",
    send_scores_in_emails: true,
    read_notification_privacy_info: false,
    collapsed_modules: [1, 2, 3],
    custom_colors: { "course_1" => "#ff00aa", "course_2" => "#00ff00" },
    last_checked: Time.utc(2025, 1, 15, 12, 30, 0)
  }
)

upv = UserPreferenceValue.create!(
  user: user,
  key: "gradebook_settings",
  sub_key: "course_1",
  value: { "sort_by" => "name", "ascending" => true, "filters" => ["late", "missing"] }
)

token = user.access_tokens.create!(
  purpose: "yaml_test",
  scopes: ["url:GET|/api/v1/courses", "url:POST|/api/v1/courses/:course_id/assignments"]
)

dev_key = DeveloperKey.create!(
  account: root,
  name: "YAML Dev Key",
  scopes: ["url:GET|/api/v1/users/:user_id/profile", "url:PUT|/api/v1/courses/:id"]
)

std_default = GradingStandard.create!(
  context: root,
  title: "Default Scheme",
  data: GradingStandard.default_grading_scheme
)

std_points = GradingStandard.create!(
  context: root,
  title: "Points Scheme",
  points_based: true,
  scaling_factor: 4.0,
  standard_data: {
    "0" => { name: "A", value: "3.6" },
    "1" => { name: "B+", value: "3.2" },
    "2" => { name: "C", value: "2.5" },
    "3" => { name: "F", value: "0" }
  }
)

std_special = GradingStandard.create!(
  context: course,
  title: "Special Names",
  data: [["Y", 0.9], ["yes", 0.8], ["100%", 0.7], ["A: Excellent", 0.6], ["Zoë ✓", 0.5], ["F", 0.0]]
)

assignment = course.assignments.create!(
  title: "YAML Assignment",
  points_possible: 100,
  allowed_extensions: ["pdf", "docx", "txt"],
  integration_data: { "vendor" => "acme", "score_scale" => 1.5, "enabled" => true },
  turnitin_settings: { originality_report_visibility: "immediate", s_paper_check: 1, internet_check: 1 }
)

ag = course.assignment_groups.create!(
  name: "Homework",
  integration_data: { "external_id" => "hw-01", "weight" => 0.25 }
)

cmod = course.context_modules.create!(
  name: "Module 1",
  prerequisites: [{ id: 10, name: "Intro", type: "context_module" }],
  completion_requirements: [
    { id: assignment.id, type: "min_score", min_score: 75.5 }
  ]
)

acct_report = AccountReport.create!(
  account: root,
  user: user,
  report_type: "grade_export_csv",
  parameters: { "enrollment_term_id" => 1, "include_deleted" => false, "extra_text" => "hello: world" }
)

brand = BrandConfig.create!(
  variables: {
    "ic-brand-primary" => "#008EE2",
    "ic-brand-font-color-dark" => "#2D3B45",
    "ic-brand-header-image" => "https://example.com/logo.png"
  }
)

rubric = Rubric.create!(
  context: course,
  title: "Essay Rubric",
  points_possible: 20,
  data: [
    {
      id: "crit_1",
      description: "Clarity",
      long_description: "Writing is clear\nand well structured.",
      points: 10.0,
      ratings: [
        { id: "r_1", description: "Full Marks", points: 10.0 },
        { id: "r_2", description: "No Marks", points: 0.0 }
      ]
    }
  ]
)

error_report = ErrorReport.create!(
  subject: "Test Error",
  data: { request_id: "abc-123", status: 500, tags: ["api", "v1"] }
)

progress = Progress.create!(
  context: course,
  tag: "yaml_test",
  results: { imported: 12, skipped: 0, warnings: ["missing due date"] }
)

plugin_setting = PluginSetting.create!(
  name: "yaml_test_plugin",
  settings: { enabled: true, endpoint: "https://example.com/hook", retries: 3 }
)

def raw_col(conn, record, col)
  table = record.class.table_name
  pk = record.class.primary_key
  conn.select_value("SELECT #{conn.quote_column_name(col)} FROM #{conn.quote_table_name(table)} WHERE #{conn.quote_column_name(pk)} = #{conn.quote(record.public_send(pk))}")
end

fixtures = []
add = lambda do |name, source, yaml_str|
  loaded = Psych.safe_load(yaml_str, permitted_classes: ADDITIONAL_ALLOWED_CLASSES, aliases: true)
  fixtures << {
    name: name,
    source: source,
    yaml: yaml_str,
    value: describe_yaml(loaded)
  }
end

# 1. Real ActiveRecord serialized columns from DB
[
  ["db_account_settings", "accounts.settings", raw_col(conn, root, "settings")],
  ["db_course_settings", "courses.settings", raw_col(conn, course, "settings")],
  ["db_course_tab_configuration", "courses.tab_configuration", raw_col(conn, course, "tab_configuration")],
  ["db_user_preferences", "users.preferences", raw_col(conn, user, "preferences")],
  ["db_user_preference_value", "user_preference_values.value", raw_col(conn, upv, "value")],
  ["db_access_token_scopes", "access_tokens.scopes", raw_col(conn, token, "scopes")],
  ["db_developer_key_scopes", "developer_keys.scopes", raw_col(conn, dev_key, "scopes")],
  ["db_grading_standard_default", "grading_standards.data", raw_col(conn, std_default, "data")],
  ["db_grading_standard_points", "grading_standards.data", raw_col(conn, std_points, "data")],
  ["db_grading_standard_special", "grading_standards.data", raw_col(conn, std_special, "data")],
  ["db_assignment_allowed_extensions", "assignments.allowed_extensions", raw_col(conn, assignment, "allowed_extensions")],
  ["db_assignment_integration_data", "assignments.integration_data", raw_col(conn, assignment, "integration_data")],
  ["db_assignment_turnitin_settings", "assignments.turnitin_settings", raw_col(conn, assignment, "turnitin_settings")],
  ["db_assignment_group_integration_data", "assignment_groups.integration_data", raw_col(conn, ag, "integration_data")],
  ["db_context_module_prerequisites", "context_modules.prerequisites", raw_col(conn, cmod, "prerequisites")],
  ["db_context_module_completion_reqs", "context_modules.completion_requirements", raw_col(conn, cmod, "completion_requirements")],
  ["db_account_report_parameters", "account_reports.parameters", raw_col(conn, acct_report, "parameters")],
  ["db_brand_config_variables", "brand_configs.variables", raw_col(conn, brand, "variables")],
  ["db_rubric_data", "rubrics.data", raw_col(conn, rubric, "data")],
  ["db_error_report_data", "error_reports.data", raw_col(conn, error_report, "data")],
  ["db_progress_results", "progresses.results", raw_col(conn, progress, "results")],
  ["db_plugin_setting_settings", "plugin_settings.settings", raw_col(conn, plugin_setting, "settings")],
].each do |name, source, raw|
  raise "nil raw YAML for #{name}" if raw.nil?
  add.call(name, source, raw)
end

# 2. Edge cases via Psych.dump
Time.zone = "America/Denver"
twz_denver = Time.zone.local(2025, 6, 15, 10, 20, 30)
Time.zone = "UTC"
twz_utc = Time.zone.local(2025, 1, 15, 12, 34, 56)

edge_cases = [
  # Primitives
  ["nil", nil],
  ["bool_true", true],
  ["bool_false", false],
  ["int_zero", 0],
  ["int_pos", 42],
  ["int_neg", -9876543210],
  ["int_max", (1 << 62) - 1],
  ["int_min", -(1 << 62)],
  ["float_zero", 0.0],
  ["float_neg_zero", -0.0],
  ["float_simple", 3.14159],
  ["float_neg", -0.0025],
  ["float_sci_large", 1.5e20],
  ["float_sci_small", 1.5e-10],
  ["float_inf", Float::INFINITY],
  ["float_neg_inf", -Float::INFINITY],
  ["float_nan", Float::NAN],
  # BigDecimal
  ["bigdec_zero", BigDecimal("0")],
  ["bigdec_frac", BigDecimal("0.9")],
  ["bigdec_neg", BigDecimal("-12.345")],
  ["bigdec_div", (BigDecimal("3.6") / BigDecimal("4.0")).round(4)],
  # Symbols
  ["sym_simple", :foo],
  ["sym_empty", :""],
  ["sym_space", :"hello world"],
  ["sym_colon", :"a:b"],
  ["sym_num", :"123"],
  ["sym_quote", :"it's"],
  ["sym_dquote", :"say \"hi\""],
  # Dates and Times
  ["date_2025", Date.new(2025, 1, 15)],
  ["date_epoch", Date.new(1970, 1, 1)],
  ["time_utc", Time.utc(2025, 1, 15, 12, 34, 56, 123456)],
  ["time_utc_zero_nsec", Time.utc(2025, 1, 15, 0, 0, 0)],
  ["time_pos_offset", Time.new(2025, 1, 15, 12, 34, 56, "+05:30")],
  ["time_neg_offset", Time.new(2025, 1, 15, 12, 34, 56, "-07:00")],
  ["datetime_utc", DateTime.new(2025, 1, 15, 12, 34, 56)],
  ["time_with_zone_utc", twz_utc],
  ["time_with_zone_denver", twz_denver],
  # Strings: quoting edge cases
  ["str_empty", ""],
  ["str_space", " "],
  ["str_two_spaces", "  "],
  ["str_lead_space", " abc"],
  ["str_trail_space", "abc "],
  ["str_both_space", " abc "],
  ["str_y", "y"],
  ["str_Y", "Y"],
  ["str_n", "n"],
  ["str_N", "N"],
  ["str_yes", "yes"],
  ["str_Yes", "Yes"],
  ["str_NO", "NO"],
  ["str_true", "true"],
  ["str_false", "false"],
  ["str_on", "on"],
  ["str_off", "off"],
  ["str_null", "null"],
  ["str_tilde", "~"],
  ["str_int", "123"],
  ["str_neg_int", "-42"],
  ["str_oct_valid", "0777"],
  ["str_oct_invalid", "08"],
  ["str_hex", "0x1f"],
  ["str_comma_int", "1,000"],
  ["str_float", "1.5"],
  ["str_dot_float", ".5"],
  ["str_inf", ".inf"],
  ["str_nan", ".nan"],
  ["str_sexagesimal", "1:23"],
  ["str_date_like", "2025-01-15"],
  ["str_time_like", "2025-01-15 12:00:00 Z"],
  ["str_sym_like", ":foo"],
  ["str_ltlt", "<<"],
  ["str_colon_space", "a: b"],
  ["str_trailing_colon", "a:"],
  ["str_hash_space", "a # b"],
  ["str_hash_start", "#comment"],
  ["str_dash", "-"],
  ["str_dash_space", "- a"],
  ["str_star", "*a"],
  ["str_amp", "&a"],
  ["str_bang", "!a"],
  ["str_at", "@a"],
  ["str_pct", "%a"],
  ["str_bracket", "[a]"],
  ["str_brace", "{a}"],
  ["str_qmark", "?a"],
  ["str_squote", "it's"],
  ["str_dquote", "say \"hi\""],
  ["str_both_quotes", "it's \"hi\""],
  ["str_backslash", "a\\b\\c"],
  # Multi-line strings
  ["str_nl_mid", "hello\nworld"],
  ["str_nl_both", "hello\nworld\n"],
  ["str_nl_two_end", "hello\nworld\n\n"],
  ["str_nl_end_only", "hello\n"],
  ["str_nl_only", "\n"],
  ["str_nl_two_only", "\n\n"],
  ["str_nl_lead_space", " hello\nworld"],
  ["str_nl_blank_mid", "hello\n\nworld\n"],
  ["str_nl_indented", "line1\n  line2\n    line3\n"],
  ["str_ctrl_tab_cr", "a\tb\rc"],
  ["str_ctrl_nul", "a\x00b"],
  # Unicode & binary
  ["str_unicode_bmp", "Zoë ✓ 日本語"],
  ["str_unicode_emoji", "Zoë ✓ 日本語 🎉"],
  ["str_unicode_multiline", "café\nnaïve\n日本語\n"],
  ["str_binary", "\x80\x81\xFF".b],
  # Long strings (line wrapping)
  ["str_long_single_word", "a" * 100],
  ["str_long_words", ("word " * 20).strip],
  # Collections
  ["empty_hash", {}],
  ["empty_array", []],
  ["empty_hwia", ActiveSupport::HashWithIndifferentAccess.new],
  ["hwia_nested", ActiveSupport::HashWithIndifferentAccess.new(
    "a" => 1,
    "b" => [true, false, nil, "yes", "Y", "line1\nline2"],
    "c" => ActiveSupport::HashWithIndifferentAccess.new("inner" => BigDecimal("2.5"))
  )],
  ["hash_mixed_keys", { :sym => 1, "str" => 2, 3 => "three", :nil_val => nil, :empty_h => {}, :empty_a => [] }],
  ["nested_arrays", [[], [[]], [[1, 2], [3, [4, 5]]], [{}]]],
  ["array_of_hashes", [{ a: 1, b: "two" }, { c: [3, 4], d: { e: "five\nsix" } }]],
  ["hash_long_values", { description: ("lorem ipsum dolor sit amet " * 5).strip, title: "Short" }],
  ["object_ostruct", OpenStruct.new(name: "Canvas", count: 42, active: true)],
  ["object_uri_https", URI.parse("https://canvas.instructure.com/courses/1?a=2")],
]

edge_cases.each do |name, val|
  add.call(name, "edge_case", Psych.dump(val))
end

out_path = File.join(__dir__, "yaml.json")
File.write(out_path, JSON.pretty_generate(fixtures) + "\n")

# Negative fixtures: invalid YAML or Ruby types outside our subset
unsupported = [
  { name: "empty_input", yaml: "" },
  { name: "unknown_tag", yaml: "--- !ruby/regexp /abc/i\n" },
  { name: "ruby_class_tag", yaml: "--- !ruby/class 'String'\n" },
  { name: "ruby_range_tag", yaml: "--- !ruby/range\nbegin: 1\nend: 5\nexcl: false\n" },
  { name: "ruby_struct_tag", yaml: "--- !ruby/struct:Point\nx: 1\ny: 2\n" },
  { name: "ruby_symbol_nonempty_invalid_tag", yaml: "--- !custom/tag foo\n" },
  { name: "unterminated_dquote", yaml: "--- \"hello\n" },
  { name: "unterminated_squote", yaml: "--- 'hello\n" },
  { name: "bad_escape", yaml: "--- \"\\q\"\n" },
  { name: "bad_unicode_escape", yaml: "--- \"\\u123\"\n" },
  { name: "unclosed_flow_seq", yaml: "--- [1, 2\n" },
  { name: "unclosed_flow_map", yaml: "--- {a: 1\n" },
  { name: "unknown_alias", yaml: "--- *missing\n" },
  { name: "invalid_bigdecimal", yaml: "--- !ruby/object:BigDecimal not_a_bd\n" },
  { name: "invalid_datetime", yaml: "--- !ruby/object:DateTime not-a-date\n" },
  { name: "bad_binary_base64", yaml: "--- !binary |-\n  !!!not-base64!!!\n" },
  { name: "trailing_garbage_after_doc", yaml: "--- 1\n...\nextra\n" },
  { name: "duplicate_key_or_bad_indent", yaml: "---\na: 1\n  b: 2\n" },
]

unsup_path = File.join(__dir__, "yaml_unsupported.json")
File.write(unsup_path, JSON.pretty_generate(unsupported) + "\n")

puts "generated #{fixtures.size} yaml fixtures (#{fixtures.count { |f| f[:source] != "edge_case" }} db, #{fixtures.count { |f| f[:source] == "edge_case" }} edge) and #{unsupported.size} unsupported fixtures"
