# frozen_string_literal: true
# Undo bbb_setup.rb's plugin so other runs on this slot see no conference plugin.
PluginSetting.where(name: "big_blue_button").delete_all
