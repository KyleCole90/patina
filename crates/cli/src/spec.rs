//! Canvas's RSpec selectors. The installed RSpec adapter constructs the
//! command line, including SPEC, exclusions, gem paths and option handling.
//! No application Rakefile or Rails environment is loaded by the launcher.
use crate::Result;
use serde_json::{Value, json};
use std::{env, path::Path, process::Command};

const DRIVER: &str = r#"
require "json"
require "rspec/core/rake_task"
opts = JSON.parse(ARGV.fetch(0))
ARGV.clear
runner = RSpec::Core::RakeTask.new
if opts["legacy"]
  runner.spec_opts = opts["legacy"]
end
runner.rspec_opts = opts["options"] if opts["options"]
runner.pattern = opts["pattern"] if opts["pattern"]
if opts["exclude_list"]
  require_relative "lib/tasks/parallel_exclude"
  runner.pattern = Tasks::ParallelExclude::AVAILABLE_FILES
elsif opts["canvas"]
  files = Rake::FileList[*opts["files"]].exclude(%r{spec(?:_canvas)?/selenium})
  Gem.loaded_specs.each_value do |gem|
    dir = File.join(gem.full_gem_path, "spec_canvas")
    files << dir if File.directory?(dir)
  end
  runner.spec_opts += ["-e", ENV["SINGLE_TEST"]] if ENV["SINGLE_TEST"]
  if opts["workers"]
    files = files.flat_map { |p| Dir[p + "/[^selenium]**/*_spec.rb"] }.sort
    files = files.each_slice(opts["workers"]).filter_map { |group| group[opts["index"]] }
  end
  runner.pattern = files
end
runner.run_task(true)
"#;

fn launch(opts: &Value) -> Result<std::process::Child> {
    Ok(Command::new("bundle")
        .args(["exec", "ruby", "-e", DRIVER, "--", &opts.to_string()])
        .env("RAILS_ENV", "test")
        .env("RACK_ENV", "test")
        .spawn()?)
}

fn execute(opts: Value) -> Result<()> {
    if !launch(&opts)?.wait()?.success() {
        return Err("RSpec failed".into());
    }
    Ok(())
}

pub fn run(selector: &str, files: Option<&str>) -> Result<()> {
    let all = [
        "{gems,vendor}/plugins/*/spec_canvas/**/*_spec.rb",
        "spec/**/*_spec.rb",
    ];
    match selector {
        "spec" | "default" => {
            // rspec-rails registers the default action before the Canvas
            // task adds gem and plugin specs under the same name.
            execute(json!({}))?;
            let mut opts = json!({"canvas":true,"files":all});
            if let Ok(n) = env::var("IN_MEMORY_DB") {
                let count = n.parse::<usize>().unwrap_or(1).max(1);
                opts["workers"] = count.into();
                let mut children = vec![];
                for i in 0..count {
                    opts["index"] = i.into();
                    children.push(launch(&opts)?);
                }
                let mut failures = 0;
                for mut child in children {
                    if !child.wait()?.success() {
                        failures += 1;
                    }
                }
                std::process::exit(failures);
            }
            execute(opts)
        }
        "plugin_non_parallel" => execute(json!({"exclude_list":true})),
        "selenium_non_parallel" => {
            execute(json!({"options":["--format","doc","--tag non_parallel"],"pattern":files}))
        }
        "doc" | "plugin_doc" => {
            let pattern = if selector == "doc" {
                "spec/**/*/*_spec.rb"
            } else {
                "{gems,vendor}/plugins/**/spec/**/*/*_spec.rb"
            };
            execute(json!({"legacy":["--format","specdoc","--dry-run"],"pattern":pattern}))
        }
        "models"
        | "services"
        | "controllers"
        | "views"
        | "helpers"
        | "lib"
        | "selenium"
        | "coverage"
        | "plugins:rspec_on_rails" => {
            let path = format!("spec/{selector}");
            if Path::new(&path).is_dir() {
                execute(json!({"pattern":format!("./{path}/**/*_spec.rb")}))?;
            }
            let pattern = match selector {
                "coverage" => json!(all),
                "plugins:rspec_on_rails" => json!("vendor/plugins/rspec-rails/spec/**/*/*_spec.rb"),
                _ => json!(format!("{path}/**/*_spec.rb")),
            };
            let options = env::current_dir()?.join("spec/spec.opts");
            execute(json!({"legacy":["--options",options],"pattern":pattern}))
        }
        _ => Err(format!("Unknown spec selector {selector}").into()),
    }
}

pub fn coverage(dir: &str) -> Result<()> {
    let pattern = format!("{dir}/.resultset.json");
    println!("Coverage Dir: {pattern}}}");
    println!("Matching Files: ");
    // Keep SimpleCov's own file globbing, profile, and formatter pipeline.
    let status = Command::new("bundle")
        .args([
            "exec",
            "ruby",
            "-r./spec/canvas_simplecov",
            "-e",
            r#"
files = Dir[ARGV.fetch(0)]
puts files
SimpleCov.collate(files, "canvas_rails") do
  formatter SimpleCov::Formatter::MultiFormatter.new([
    SimpleCov::Formatter::SimpleFormatter,
    SimpleCov::Formatter::HTMLFormatter
  ])
end
"#,
            "--",
            &pattern,
        ])
        .status()?;
    if !status.success() {
        return Err("SimpleCov failed".into());
    }
    Ok(())
}

// The installed rspec-rails adapter registers per-directory test types
// before Canvas adds its own names. Older adapters require a top-level
// CodeStatistics constant, which current railties no longer provide.
pub fn stats() -> Result<()> {
    crate::ruby_tool(
        r##"
require "active_support/all"
require "rails/code_statistics"
require_relative "lib/code_statistics_helper"
Dir["spec/*"].select { |dir| File.directory?(dir) && !Dir["#{dir}/**/*_spec.rb"].empty? }.each do |dir|
  name = "#{File.basename(dir).singularize.capitalize} specs"
  Rails::CodeStatistics.register_directory(name, dir)
  ::CodeStatistics::TEST_TYPES << name
end
CodeStatisticsHelper.register_all_spec_directories
"##,
        "statsetup",
        &[],
    )
}
