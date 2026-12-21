# Gary

Gary is a macOS desktop shell made up of a background daemon, a top menu bar, transient indicators, and interactive desktop apps.

## Language

### Runtime

**Daemon**:
The headless background process that owns the Hyper Key, global Hotkeys, Reserved Menu Bar Space, and live Theme state so they survive Shell restarts.
_Avoid_: Server, agent, service

**Shell**:
The single UI process that renders the Menu Bar, Panels, OSDs, and Gary Apps on one shared GPU context and hosts compiled-in Plugins.
_Avoid_: App, frontend, client, bar process

**Theme**:
The live color palette and visual styling shared across the Shell and connected desktop clients, supporting temporary preview, commit, and revert.
_Avoid_: Skin, stylesheet, appearance

**Display**:
A connected physical or virtual monitor on which the Shell can render a Menu Bar or Surfaces.
_Avoid_: Screen, monitor

**Reserved Menu Bar Space**:
The screen-edge area reserved by the Menu Bar on each Display and published by the Daemon so window managers do not place windows underneath it.
_Avoid_: Inset, strut, margin

### Input and Capabilities

**Hyper Key**:
A dedicated modifier key (typically remapped from Caps Lock) intercepted by the Daemon for global Hotkeys, combinable with modifiers such as Shift.
_Avoid_: Super, Meh, Capslock shortcut

**Hotkey**:
A user-configured global keyboard shortcut (such as `hyper+return` or `cmd+space`) intercepted by the Daemon.
_Avoid_: Shortcut, keybinding, binding

**Media Key**:
A macOS hardware key (volume, mute, brightness, playback) routed by the Shell to Plugins.
_Avoid_: Hardware key, function key

**Topic**:
A named stream of live system state (such as audio, Wi-Fi, battery, or clock) that Plugins subscribe to.
_Avoid_: Feed, signal, event stream

**Capability**:
A host action a Plugin declares it is allowed to invoke (such as controlling audio or scanning Wi-Fi).
_Avoid_: Privilege, scope, host API

**Permission**:
A macOS privacy grant (such as Accessibility, Location, Bluetooth, or Calendar) that the user approves in System Settings.
_Avoid_: Capability, entitlement

### Plugins and Surfaces

**Plugin**:
An installable or compiled-in feature unit in Gary's ecosystem. A plugin provides one or more kinds of user presence: a Menu Bar Item, an OSD, or a Gary App.
_Avoid_: Extension, addon, module

**Surface**:
Any single visible UI canvas owned by a Plugin, such as a Menu Bar Item, Panel, OSD, or Gary App window.
_Avoid_: View, window, canvas

**Menu Bar**:
Gary's top strip across each Display that hosts Menu Bar Items.
_Avoid_: Bar, status bar, top bar

**System Menu Bar**:
macOS's native top menu bar, which Gary hides by default and can reveal on demand.
_Avoid_: Native bar, macOS bar

**Menu Bar Item**:
A plugin item placed in the Menu Bar that displays live status and may open a Panel when clicked. It does not own a floating OSD.
_Avoid_: Widget, bar widget, pill

**Panel**:
A dropdown window anchored beneath a Menu Bar Item when clicked.
_Avoid_: Popover, dropdown, menu

**OSD**:
A transient floating on-screen indicator triggered by a hardware key or system event (such as volume or brightness), independent of any Menu Bar Item.
_Avoid_: HUD, banner, popup

**Gary App**:
An interactive desktop tool (such as Launcher or Theme Picker) that opens on demand as its own window and never lives in the Menu Bar.
_Avoid_: Overlay, widget, tool
