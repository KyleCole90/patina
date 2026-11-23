# frozen_string_literal: true

#
# Copyright (C) 2026 - present Instructure, Inc.
#
# This file is part of Canvas.
#
# Canvas is free software: you can redistribute it and/or modify it under
# the terms of the GNU Affero General Public License as published by the Free
# Software Foundation, version 3 of the License.
#
# Canvas is distributed in the hope that it will be useful, but WITHOUT ANY
# WARRANTY; without even the implied warranty of MERCHANTABILITY or FITNESS FOR
# A PARTICULAR PURPOSE. See the GNU Affero General Public License for more
# details.
#
# You should have received a copy of the GNU Affero General Public License along
# with this program. If not, see <http://www.gnu.org/licenses/>.

# Server half of the external test mode (rust/docs/test-mode-contract.md).
# Loaded by config/environments/test.rb only when CANVAS_TEST_SERVER_MODE=1.
# Each X-Canvas-Test-* header stands in for a stub the spec process would
# have put on the in-process app. Run Puma with one thread: Timecop is global.

require "timecop"

module CanvasTestMode
  def self.current
    Thread.current[:canvas_test_mode] || {}
  end

  # the per-example resets from spec_helper's reset_all_the_things! that
  # touch server-side caches
  def self.reset_caches!
    LocalCache.reset
    Time.zone = "UTC"
    LoadAccount.force_special_account_reload = true
    Account.clear_special_account_cache!(force: true)
    PluginSetting.current_account = nil
    AdheresToPolicy::Cache.clear
    Setting.reset_cache!
    HostUrl.reset_cache!
    Notification.reset_cache!
    Folder.reset_path_lookups!
    Attachment.current_root_account = nil
    DynamicSettings.reset_cache!
    RequestStore.clear!
    MultiCache.reset
    TermsOfService.skip_automatic_terms_creation = true
    LiveEvents.clear_context!
    PageView.reset_cache! if PageView.respond_to?(:reset_cache!)
    # specs create and delete switchman_shards rows; a cached shard outlives them
    Switchman::Shard.clear_cache
    Switchman::Shard.default(reload: true)
  end

  class Middleware
    def initialize(app)
      @app = app
    end

    def call(env)
      header = ->(name) { env["HTTP_X_CANVAS_TEST_#{name}"] }
      CanvasTestMode.reset_caches! if header["RESET"] == "1"
      Thread.current[:canvas_test_mode] = {
        pseudonym_id: header["PSEUDONYM"],
        forgery: header["FORGERY"]&.then { |v| v == "1" },
        domain_root_account_id: header["DOMAIN_ROOT_ACCOUNT"],
        host: header["HOST"],
        rcs_host: header["RCS_HOST"],
        cdn_host: header["CDN_HOST"]
      }
      if (now = header["NOW"])
        (header["TIME_FROZEN"] == "1") ? Timecop.freeze(Time.iso8601(now)) : Timecop.travel(Time.iso8601(now))
      end
      status, headers, body = @app.call(env)
      # bodies can stream after call returns, so keep the state until close
      [status, headers, Rack::BodyProxy.new(body) { finish }]
    rescue Exception # rubocop:disable Lint/RescueException
      finish
      raise
    end

    private

    def finish
      Timecop.return
      Thread.current[:canvas_test_mode] = nil
    end
  end

  # create_session/user_session in specs
  module PseudonymSessionRecord
    def record
      id = CanvasTestMode.current[:pseudonym_id]
      id ? Pseudonym.find(id) : super
    end
  end

  # enable_forgery_protection in specs
  module ForgeryProtection
    def allow_forgery_protection
      forgery = CanvasTestMode.current[:forgery]
      forgery.nil? ? super : forgery
    end
  end

  # selenium's HostUrl stubs and CANVAS_CDN_HOST
  module HostUrlOverrides
    def default_host
      CanvasTestMode.current[:host] || super
    end

    def file_host(*)
      CanvasTestMode.current[:host] || super
    end

    def cdn_host
      CanvasTestMode.current[:cdn_host] || super
    end
  end

  # stub_rcs_config: the rich content service host, and the services JWT
  # secrets it signs with
  module RichContentSettings
    private

    def service_settings
      host = CanvasTestMode.current[:rcs_host]
      host ? { RICH_CONTENT_APP_HOST: host } : super
    end
  end

  module RcsCredentials
    RCS_SECRETS = %i[signing_secret encryption_secret].freeze

    def dig(*keys)
      rcs = CanvasTestMode.current[:rcs_host] && keys.first == :canvas_security && RCS_SECRETS.include?(keys[1])
      rcs ? "astringthatisactually32byteslong" : super
    end
  end

  # api_call(..., domain_root_account:)
  module DomainRootAccount
    def default_domain_root_account
      id = CanvasTestMode.current[:domain_root_account_id]
      id ? Account.find(id) : super
    end
  end
end

Rails.application.config.middleware.insert_before 0, CanvasTestMode::Middleware

ActiveSupport.on_load(:action_controller_base) do
  prepend CanvasTestMode::ForgeryProtection
  singleton_class.prepend CanvasTestMode::ForgeryProtection
end

Rails.application.config.to_prepare do
  PseudonymSession.prepend CanvasTestMode::PseudonymSessionRecord
  HostUrl.singleton_class.prepend CanvasTestMode::HostUrlOverrides
  LoadAccount.singleton_class.prepend CanvasTestMode::DomainRootAccount
  Services::RichContent.singleton_class.prepend CanvasTestMode::RichContentSettings
  Rails.application.credentials.singleton_class.prepend CanvasTestMode::RcsCredentials
  Account.time_zone_attribute_defaults[:default_time_zone] = "UTC"
end
