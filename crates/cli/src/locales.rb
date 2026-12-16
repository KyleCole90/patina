# Use Canvas's i18n gem for placeholder checks, plural handling and LOLZ,
# and Psych for the locale files consumed by Ruby applications.
require "active_support/all"
require "i18n_tasks"
require "optparse"

Hash.include I18nTasks::HashExtensions
mode = ARGV.shift
base = "config/locales/generated/en.yml"

def transform(value, &convert)
  case value
  when Hash
    before = @count
    result = value.transform_values { |v| transform(v, &convert) }
    print "." if @count > before
    result
  when Array then value.map { |v| transform(v, &convert) }
  when String
    @count += 1
    convert.call(value)
  else value
  end
end

def translations(path, prompt)
  return YAML.safe_load_file(path) if path
  loop do
    puts prompt
    file = $stdin.readline.strip
    return YAML.safe_load_file(file) if File.file?(file)
  rescue Psych::Exception
    next
  end
end

def confirm(items, description)
  loop do
    puts "Warning: #{items.size} #{description}. What would you like to do?",
         " [C] continue anyway", " [V] view #{description}", " [D] debug", " [Q] quit"
    case $stdin.readline.strip.upcase
    when "C" then return :accept
    when "Q" then return :abort
    when "V" then puts items.join("\n")
    when "D" then require "debug"; binding.break
    end
  end
end

case mode
when "lock"
  locales = []
  parser = OptionParser.new do |opts|
    opts.banner = "Usage: rake i18n:lock -- [options] [keys]"
    opts.separator ""
    opts.separator "Options:"
    opts.on("-lCODE", "--locale=CODE", "Specific locale only") { |v| locales << v }
    opts.on("-h", "--help", "Show this message") { puts opts; exit }
  end
  parser.parse!(ARGV)
  if ARGV.empty?
    puts parser
    exit
  end
  Dir.chdir("config/locales")
  data = YAML.safe_load_file("locales.yml")
  Dir.each_child(".") do |file|
    next if File.directory?(file) || %w[locales.yml en.yml].include?(file)
    locale = File.basename(file, ".yml")
    next unless locales.empty? || locales.include?(locale)
    values = YAML.safe_load_file(file)
    ARGV.each do |path|
      keys = path.split(".")
      value = values.dig(locale, *keys)
      if value.nil?
        puts "Invalid key #{path} for #{locale}"
        exit 1
      end
      data.fetch(locale).deep_merge!(keys.reverse.inject(value) { |v, k| { k => v } })
    end
  end
  File.write("locales.yml", YAML.dump(data))
when "lolz"
  start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
  @count = 0
  I18n.extend I18nTasks::Lolcalize
  strings = transform(YAML.safe_load_file(base).fetch("en")) { |v| I18n.let_there_be_lols(v) }
  puts
  File.write("config/locales/lolz.yml", {"lolz" => strings}.to_yaml(line_width: -1))
  elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - start
  puts "\nFinished generating LOLZ from #{@count} strings in #{elapsed} seconds"
  file = "config/locales/locales.yml"
  locales = YAML.safe_load_file(file)
  unless locales["lolz"]
    locales["lolz"] = {"locales" => {"lolz" => "LOLZ (crowd-sourced)"}, "crowdsourced" => true}
    File.write(file, locales.to_yaml(line_width: -1))
    puts "Added LOLZ to locales"
  end
when "import", "autoimport"
  auto = mode == "autoimport"
  source, translated = auto ? [ARGV[1].presence || base, ARGV.fetch(0)] : ARGV
  original = translations(source, "Enter path to original en.yml file:")
  incoming = translations(translated, "Enter path to translated file:")
  importer = I18nTasks::I18nImport.new(original, incoming)
  locale = importer.language
  raise "Invalid locale" unless /\A[\w-]+\z/.match?(locale)
  file = "config/locales/#{locale}.yml"
  I18n.load_path += Dir[file, "config/locales/locales.yml"]
  errors = []
  result = importer.compile_complete_translations do |items, description|
    if !auto
      confirm(items, description)
    elsif description.include?("mismatches")
      errors.concat(items)
      :discard
    else
      :accept
    end
  end
  exit unless result
  content = {locale => result}.to_yaml(line_width: -1)
  if auto
    content.prepend("# This YAML file is auto-generated from a Transifex import.\n# Do not edit it by hand, your changes will be overwritten.\n")
  end
  File.write(file, content)
  puts({language: locale, errors: errors}.to_json) if auto
end
