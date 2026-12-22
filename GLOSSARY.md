# Gary glossary

Gary is a macOS desktop shell made up of a background Daemon, a top Menu Bar, transient OSDs, and interactive Gary Apps. Use these canonical terms in code, docs, and RFCs, and avoid the listed alternatives.

## Runtime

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

## Input and capabilities

**Hyper Key**:
A dedicated modifier key (typically remapped from Caps Lock) intercepted by the Daemon for global Hotkeys, combinable with modifiers such as Shift.
_Avoid_: Super, Meh, Capslock shortcut

**Hotkey**:
A user-configured global keyboard shortcut (such as `hyper+return` or `cmd+space`) intercepted by the Daemon.
_Avoid_: Shortcut, keybinding, binding

**Media Key**:
A macOS hardware key (volume, mute, brightness, or playback) routed by the Shell to Plugins.
_Avoid_: Hardware key, function key

**Topic**:
A named stream of live system state (such as audio, Wi-Fi, battery, or clock) that Plugins subscribe to.
_Avoid_: Feed, signal, event stream

**Capability**:
A host action a Plugin declares it can invoke (such as controlling audio or scanning Wi-Fi).
_Avoid_: Privilege, scope, host API

**Permission**:
A macOS privacy grant (such as Accessibility, Audio Capture, Automation, Bluetooth, Calendars, Camera, or Location) that you approve in System Settings.
_Avoid_: Capability, entitlement

## Plugins and surfaces

**Plugin**:
A compiled-in feature unit in `crates/gary-plugins` implementing `GaryPlugin`. A Plugin provides one kind of user presence: a Menu Bar Item (with optional Panel) or an OSD.
_Avoid_: Extension, addon, module

**Surface**:
Any single visible UI area owned by a Plugin, such as a Menu Bar Item, Panel, OSD, or Gary App window.
_Avoid_: View, window, canvas

**Menu Bar**:
Gary's top strip across each Display that hosts Menu Bar Items.
_Avoid_: Bar, status bar, top bar

**System Menu Bar**:
macOS's native top menu bar, which Gary hides by default and can reveal on demand.
_Avoid_: Native bar, macOS bar

**Menu Bar Item**:
A Plugin item placed in the Menu Bar that displays live status and may open a Panel when clicked. It does not own a floating OSD.
_Avoid_: Widget, bar widget, pill

**Panel**:
A floating menu anchored beneath a Menu Bar Item when clicked.
_Avoid_: Popover, dropdown, menu

**OSD**:
A transient floating on-screen indicator triggered by a Media Key or system event (such as volume or brightness), independent of any Menu Bar Item.
_Avoid_: HUD, banner, popup

**Gary App**:
An interactive desktop application (such as **Launcher**, **Theme Picker**, **Equalizer**, or **Camera**) that opens on demand as its own window and never lives in the Menu Bar.
_Avoid_: Overlay, widget, tool
