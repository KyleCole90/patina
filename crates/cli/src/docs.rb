# Run the documentation tools on the route DSL without booting the application.
require "action_controller"
require "active_support/all"
require "zeitwerk"
require "oj"
require "yard"
require "yard-appendix"
require_relative "config/initializers/json"
require_relative "lib/api_route_set"
require_relative "lib/token_scopes_helper"
require_relative "lib/lti/re_reg_constraint"

module CanvasRails
  class Application
    # The permission registry defines its data before registering app hooks.
    # No application initialization callbacks run during documentation.
    def self.config = self
    def self.to_prepare(&block) = (@prepare ||= []) << block
    def self.after_initialize(&block) = (@after ||= []) << block
    def self.routes = @routes ||= ActionDispatch::Routing::RouteSet.new
    def self.routes_reloader = self
    def self.paths = ["config/routes.rb"]
    def self.reload_routes! = load("config/routes.rb")
  end
end

module Rails
  def self.application = CanvasRails::Application
  def self.root = Pathname.pwd
  def self.env = ActiveSupport::EnvironmentInquirer.new(ENV.fetch("RAILS_ENV", "development"))
end

module Schemas
end
loader = Zeitwerk::Loader.new
loader.push_dir("lib/schemas", namespace: Schemas)
loader.setup
if ARGV.first == "openapi"
  require "swagger_yard"
  module Api
    PER_PAGE = 10
    MAX_PER_PAGE = 100
  end
  require_relative "lib/token_scopes"
  require_relative "lib/swagger_yard/open_api_generator"
  # SwaggerYard normally asks each loaded controller for its path. Use
  # the source class name so documenting a route never loads a controller.
  module ControllerMetadata
    def extended_attributes
      return {} unless api_group.class_name.end_with?("Controller")
      { "x-controller" => api_group.class_name.delete_suffix("Controller").underscore,
        "x-action" => ruby_method.to_s }
    end
  end
  SwaggerYard::Operation.prepend(ControllerMetadata)
  Rails.application.reload_routes!
  SwaggerYard::OpenApiGenerator.generate(output_path: File.expand_path(ARGV.fetch(1, "public/doc/openapi/canvas.openapi.yaml")), canvas_root: Dir.pwd)
  exit
end
# Permissions use Canvas implicit keys and English default strings.
def I18n.t(key, default = nil, **options)
  I18n.interpolate(default || key, options)
end
DOC_FORMAT = ENV.fetch("OUTPUT_FORMAT", "html")
DOC_DIR = DOC_FORMAT == "markdown" ? "public/doc/api_md" : "public/doc/api"
API_DOC_DIR = Rails.root.join(DOC_DIR)
DOC_OPTIONS = {all_resource_appendixes: false}.freeze
YARD::Tags::Library.define_tag("A Data Model", :model)
YARD::Tags::Library.define_tag("A schema to include with a controller's doc page", :include)
YARD::CLI::Yardoc.run("-e", "doc/api/api_routes.rb", "--title", "Canvas REST API",
  "-p", "doc", "-t", "api", "--readme", "doc/api/README.md", "-o", API_DOC_DIR.to_s,
  "--asset", "doc/images:images", "--asset", "doc/examples:examples", "--format", DOC_FORMAT,
  "app/controllers/**/*.rb", "{gems,vendor}/plugins/*/app/controllers/**/*.rb",
  "{gems,vendor}/plugins/*/lib/*.rb")
puts "API Documentation successfully generated in #{DOC_DIR}"
puts "See #{DOC_DIR}/index.html" if DOC_FORMAT == "html"
puts "See #{DOC_DIR}/Readme.md" if DOC_FORMAT == "markdown"
