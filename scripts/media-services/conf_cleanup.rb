# frozen_string_literal: true
# Undo conf_setup.rb's plugin so other runs on this slot see no conference plugin.
PluginSetting.where(name: "wimba").delete_all
