# frozen_string_literal: true
# Undo canvadoc_setup.rb's plugin so other runs on this slot see Canvadocs off.
PluginSetting.where(name: "canvadocs").delete_all
