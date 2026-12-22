---
version: alpha
name: Gary Tinted Glass
description: Native macOS 27.3 desktop shell design system built with Rune SystemMaterial surfaces, live Theme derivation, and WCAG AA contrast enforcement.
---

# Gary design system

## Overview

Gary is a macOS 27.3 Apple Silicon desktop shell modeled on native macOS hardware utilities. Its visual language combines the tight density of Control Center Panels, a Spotlight-class **Launcher**, a tabletop audio-rack **Equalizer**, and a vinyl-shelf cover-flow **Theme Picker**.

Every Surface uses the Tinted Glass treatment: a native macOS `SystemMaterial` backdrop under a restrained vertical tint wash, a `1px` outer rim, and a `1px` top specular edge. Chrome stays monochrome so live data and album artwork carry the visual weight. Accent color appears sparingly for focus, active curves, carets, and selected frames.

Gary derives every live color token from the active Theme at runtime inside `ThemeTokens::from_theme` (`crates/gary-ui/src/tokens.rs`). Rune logical points map 1:1 to `px` YAML tokens and render at 2x physical pixels on Retina Displays.

## Colors

Gary derives its palette dynamically from `palette.toml` and `theme.json`, then enforces contrast before rendering. The dark tokens below reflect `Palette::builtin_dark()` in `crates/gary-config/src/palette.rs`. The `light` group reflects the default light fallback (`#f5f5f7` and `#1d1d1f`) in `crates/gary-theme/src/catalog.rs`.

```yaml
colors:
  primary: "#7aa2f7"
  on-primary: "#16161e"
  background: "#16161e"
  surface: "#1f2335"
  surface-bright: "#26262e"
  surface-dim: "#14141b"
  surface-container-low: "#34353d"
  surface-container: "#3c3d45"
  surface-container-high: "#3e3f47"
  surface-container-highest: "#44454d"
  on-surface: "#e5e9f0"
  on-surface-variant: "#bac0c9"
  secondary: "#a4a7b2"
  outline: "rgba(229, 233, 240, 0.145)"
  outline-variant: "rgba(229, 233, 240, 0.085)"
  good: "#9ece6a"
  warn: "#e0af68"
  error: "#f7768e"
  thumb: "#fafafa"
  light:
    background: "#f5f5f7"
    surface: "#fafafb"
    surface-dim: "#f0f0f2"
    on-surface: "#1d1d1f"
    on-surface-variant: "#4e4e52"
    good: "#2b752f"
    warn: "#9a5b00"
    error: "#b71c1c"
```

The derivation rules keep every user Theme legible:

- **Mode threshold.** `ThemeTokens::from_theme` classifies a Theme as dark when `background.relative_luminance() < 0.45` and light otherwise.
- **Glass wash stops.** `glass_gradient()` paints `surface_top` to `surface_bottom` at `0.72` to `0.78` alpha in dark mode, and `0.82` to `0.88` alpha in light mode.
- **Menu Bar tint cap.** In `BarBackground::Glassy`, `crates/gary-shell/src/bar_layout.rs` clamps `theme.bar.glassy_alpha` to `0.0..=0.35` in both dark and light themes behind `SystemMaterial::Backdrop` (`CABackdropLayer` with `blur(18.0)`, `saturation(1.6)`, dark `brightness(0.54)`, light `brightness(0.54)` and `lift(0.46)`, falling back to `MacVisualEffectMaterial::UnderWindowBackground`). `ThemeTokens::for_bar` enforces WCAG AA contrast across `fg`, `fg_secondary`, `fg_muted`, and status icons against the translucent bar luminance bounds, and the Shell syncs `NSApplication.appearance` to the active Theme mode.
- **Guaranteed contrast.** `ensure_alpha_contrast` checks every text and semantic status color against both gradient stops under both sRGB and Rune's linear-light alpha blending. It nudges RGB toward white or black before raising alpha so every text token stays at or above `4.6:1` (safely clearing WCAG 2.1 AA `4.5:1` after 8-bit quantization).
- **Accent rationing.** Reserve `primary` (`tokens.accent`) for the **Launcher** caret and query selection fill, active **Equalizer** curve strokes and selected handles, active pill borders, and the selected **Theme Picker** card border. Keep Panel sliders, toggle switches, and list rows monochromatic.
- **Semantic status.** Use `good`, `warn`, and `error` only for real state (connectivity, battery, destructive confirmation prompts, and audio problems).

## Typography

Gary sets all interface text in one family, `SF Pro` (`FontTheme::default().family`), with three weights (`400`, `500`, and `600`). Size, weight, and opacity carry hierarchy instead of competing typefaces.

```yaml
typography:
  caption-pill:
    fontFamily: SF Pro
    fontSize: 17px
    fontWeight: 600
    lineHeight: 1.2
  search-input:
    fontFamily: SF Pro
    fontSize: 16px
    fontWeight: 400
    lineHeight: 1.25
  app-title:
    fontFamily: SF Pro
    fontSize: 15px
    fontWeight: 600
    lineHeight: 1.25
  panel-title:
    fontFamily: SF Pro
    fontSize: 13.5px
    fontWeight: 600
    lineHeight: 1.25
  body-md:
    fontFamily: SF Pro
    fontSize: 12.5px
    fontWeight: 400
    lineHeight: 1.35
  body-md-strong:
    fontFamily: SF Pro
    fontSize: 12.5px
    fontWeight: 500
    lineHeight: 1.35
  body-sm:
    fontFamily: SF Pro
    fontSize: 12px
    fontWeight: 400
    lineHeight: 1.35
  label-md:
    fontFamily: SF Pro
    fontSize: 11.5px
    fontWeight: 400
    lineHeight: 1.3
    fontFeature: "'tnum' 1"
  label-sm:
    fontFamily: SF Pro
    fontSize: 11px
    fontWeight: 500
    lineHeight: 1.25
  metric-sm:
    fontFamily: SF Pro
    fontSize: 11px
    fontWeight: 400
    lineHeight: 1.25
    fontFeature: "'tnum' 1"
  kbd-label:
    fontFamily: SF Pro
    fontSize: 10px
    fontWeight: 500
    lineHeight: 1.1
  badge-label:
    fontFamily: SF Pro
    fontSize: 10px
    fontWeight: 600
    lineHeight: 1.0
```

Apply these rules to text and icons:

- **Tabular numerals.** Set `fontFeature: "'tnum' 1"` on every numeric readout: volume, brightness, clock, temperature, dB gain, frequency labels, and calculator expressions.
- **Single-line truncation.** Truncate row labels, headers, and Menu Bar labels on one line with ellipses. Avoid wrapping list items.
- **Hover marquee.** When a Menu Bar label exceeds its width (`MARQUEE_CHAR_WIDTH_FACTOR = 0.54`), fade the resting right edge and scroll linearly at `44 px/s` with a `36px` gap on hover.
- **Icons.** Use native SF Symbols via `PlatformSymbolProvider` at `14px` default, `13.5px` inside `28px` icon buttons, and `16px` inside OSDs. Center row icons in an `18x18px` slot. Use cached SVG rasterization only for `Icon::BluetoothWave`.

## Layout

Gary uses compact, fixed-width floating Surfaces anchored to Display edges or centered over the active Display. A `4px` base unit governs spacing, with `6px`, `10px`, and `14px` steps matching native macOS Menu Bar density.

```yaml
spacing:
  unit: 4px
  xs: 4px
  item: 2px
  sm: 8px
  bar-padding-x: 10px
  md: 12px
  panel-padding: 14px
  lg: 16px
  xl: 24px
  bar-height: 32px
```

Each Surface family defines its own fixed geometry:

- **Menu Bar.** `32px` tall with `10px` horizontal edge padding, `2px` item gap, and `12px` section gap across five sections (`Left`, `CenterBegin`, `Center`, `CenterEnd`, and `Right`). On Displays with a hardware notch, `bar_layout.rs` splits the bar into `bar.left-wing`, `bar.notch-gap`, and `bar.right-wing` inside the Reserved Menu Bar Space published by `garyd`.
- **Panels.** `14px` internal padding, `12px` vertical gap between sections, and `14px` transparent outer clearance for drop shadow bleed. Built-in Panel widths are `236px` (Menu), `256px` (Clock), `264px` (Power), `296px` (Audio, Bluetooth, Network, Monitor, Now Playing, and Weather), and `332px` (Agents).
- **OSDs.** `240px` wide with `16px` horizontal padding, `10px` vertical padding, `12px` gap between icon, track, and percentage readout, and `12px` outer shadow clearance.
- **Launcher.** `560px` wide with a `52px` search bar, `16px` horizontal content padding, `360px` maximum scrollable results height, a `32px` keyboard hint footer, and `14px` outer shadow clearance.
- **Equalizer.** `640px` wide with `24px` horizontal padding, `14px` vertical padding, `10px` vertical gap, and `16px` outer shadow clearance.
- **Camera.** `640px` wide with a `608x342px` 16:9 preview viewport, collapsible 2-row Settings drawer, and `14px` outer shadow clearance.
- **Theme Picker.** `768x475px` centered card flanked by `84x440px` slices separated by `10px` gaps, with a `40px` tall caption pill placed `26px` below the deck. Below `920px` Display width, `compute_layout` scales all card dimensions proportionally down to `0.42`.

## Elevation & Depth

Depth relies on native macOS materials, a `1px` specular edge, and restrained drop shadows rather than heavy dark borders or multi-layer fills.

- **Native materials.** `gary_ui::glass_surface_with_kind` applies `SystemMaterial::Popover` to Panels and OSDs, and `SystemMaterial::Glass` to **Launcher**, **Equalizer**, and **Camera**. The Menu Bar uses `SystemMaterial::Backdrop` (`CABackdropLayer` with `blur(18.0)`, `saturation(1.6)`, dark `brightness(0.54)`, light `brightness(0.54)` and `lift(0.46)`, falling back to `UnderWindowBackground`) behind the `0.0..=0.35` theme tint for clearer, richer behind-window glass. Never use persistent `.backdrop_blur()` on macOS Metal Surfaces; it flips `framebufferOnly = false` and pins extra GPU blit memory.
- **Tinted Glass stack.** Inside the clipped rounded container, render a `180deg` vertical gradient from `surface_top` to `surface_bottom`, a `1px` outer border in `tokens.border`, and a `1px` inner top specular highlight (`y: 1px`, white at alpha `31/255` in dark mode or `140/255` in light mode).
- **Shadow wrapper.** Place the outer elevation shadow (`0 1.5px 6px`, black at alpha `71/255` in dark mode or `36/255` in light mode) on a non-material wrapper element outside `SystemMaterial` so Rune renders the shadow without clipping.
- **Control elevation.** Use `1px` hairline dividers (`tokens.border_subtle`) to separate groups inside Panels and **Launcher**. Add a crisp knob shadow (`0 1px 2px rgba(0, 0, 0, 0.25)`) to slider thumbs, toggle thumbs, and the active tab in segmented controls.
- **Window layering.** `SurfaceLayer` and `OverlayHandle::set_macos_level` order Surfaces from back to front: **Theme Picker** at `Notch - 1`, **Menu Bar** at `Notch` (dropping below the System Menu Bar during top-edge reveal), Panels, OSDs, **Equalizer**, and **Camera** at `Overlay`, and **Launcher** at `Notch + 1`.

## Shapes

Corners nest concentrically: tight inner controls (`5px` to `8px`) sit inside softer outer glass shells (`14px` to `18px`).

```yaml
rounded:
  track: 2px
  xs: 4px
  kbd: 5px
  sm: 6px
  row: 7px
  md: 8px
  curve: 10px
  panel: 14px
  app: 16px
  osd: 18px
  full: 9999px
```

Follow these shape pairings:

- **Tracks and micro indicators.** Use `2px` radius on `4px` tall slider and progress tracks, and `4px` on small app icons and text selection highlights inside **Launcher**.
- **Interactive chrome.** Use `5px` for `kbd` keycaps and `18x18px` badges, `6px` for Menu Bar Item pills, square icon buttons, and active segmented tabs, `7px` for `30px` list rows, and `8px` for segmented tracks and **Equalizer** status banners.
- **Containers.** Use `10px` for the **Equalizer** frequency curve viewport and toggle switch track, `14px` for Panels, `16px` for **Launcher** and **Equalizer**, and `18px` for OSDs.
- **Full pills and circles.** Use `9999px` for slider thumbs, toggle thumbs, round icon buttons, Theme swatch dots, and the `40px` tall **Theme Picker** caption pill.
- **Theme Picker cards.** Compute corner radius continuously as `clamp(min(width, height) * 0.12, 8, 18)` in `crates/gary-theme/src/layout.rs`.

## Motion & Micro-interaction

Motion responds directly to input with zero bounce, zero overshoot, and no decorative loops.

```yaml
motion:
  state-change:
    duration: 100ms
    delay: 0ms
    timingFunction: ease-out
  card-press:
    duration: 120ms
    delay: 0ms
    timingFunction: ease-out
  card-release:
    duration: 160ms
    delay: 0ms
    timingFunction: ease-out
  surface-fade:
    duration: 150ms
    delay: 0ms
    timingFunction: ease-out
  carousel-settle:
    duration: 350ms
    delay: 0ms
    timingFunction: cubic-bezier(0.2, 0, 0, 1)
  osd-auto-hide:
    duration: 1400ms
    delay: 0ms
    timingFunction: linear
```

Follow these motion rules:

- **Immediate hover and press.** Use `state-change` (`Curve::tween_proportional(0.1, Easing::EASE_OUT)`) on interactive rows, icon buttons, segmented controls, and Menu Bar Items. Never animate non-interactive rows.
- **Cover-flow deck.** Dim non-selected **Theme Picker** cards with `surface-fade` (`Spring::smooth(0.15, 0.0)`), settle card frames and wallpaper crossfades with `carousel-settle` (`Spring::smooth(0.35, 0.0)`), scale pressed cards to `0.97` over `card-press` (`120ms`), and return to `1.0` over `card-release` (`160ms`).
- **OSD dismissal.** Hold the OSD visible for `osd-auto-hide` (`1400ms`) after a Media Key press, canceling the previous timer token and resetting on every repeat press.
- **Wheel pacing.** Accumulate precise trackpad wheel events on Menu Bar Items up to a `12px` threshold before dispatching a step event.
- **Hover-only marquee.** Keep clipped Menu Bar text static at rest and scroll linearly at `44 px/s` only while hovered.

## Voice & Content Strategy

Interface copy is part of the shell's density budget. Keep every label short enough to fit its fixed-width container without wrapping.

- **Tone.** Calm, terse, and technical. Omit exclamation marks, apologies, and conversational filler.
- **Capitalization.** Use sentence case for headings, section labels, status lines, empty states, and footer hints. Use Title Case only for product and Gary App names (**Launcher**, **Theme Picker**, **Equalizer**, **Menu Bar**, and **System Menu Bar**).
- **Terminology.** Follow `@GLOSSARY.md`. Use Daemon (never server, agent, or service), Shell (never frontend, client, or bar process), Theme (never skin, stylesheet, or appearance), Display (never screen or monitor), Menu Bar Item (never widget or pill), Panel (never popover or dropdown), OSD (never HUD or popup), Gary App (never overlay or tool), Hotkey (never shortcut or keybinding), Hyper Key (never Super or Meh), Media Key (never hardware key), and Permission (never entitlement).
- **Action labels.** Name the outcome with a verb (`Open`, `Reveal`, `Copy`, `Confirm`, `Done`, `Open Settings`). For destructive system commands in **Launcher**, switch the row to a warning tint (`tokens.warn`) and change the hint to `Confirm` on the first press before executing.
- **Empty and problem states.** State what is absent and give one next step when recovery exists: `No matching results`, `No matches`, `Connect speakers or headphones`, or `Limiter protects output below -1 dBFS`.
- **Numbers and units.** Use tabular numerals (`'tnum' 1`). Put a space before letter units (`-1 dBFS`, `0.0 dB`). Omit the space before `%` and `°C` (`25%`, `6°C`). Separate compact metadata with a middle dot (`·`), such as `Active · auto-switched per output`.

## Components

Component tokens and implementations live in these repository files:

- `@crates/gary-ui/src/tokens.rs` defines `ThemeTokens::from_theme` and `glass_gradient`.
- `@crates/gary-ui/src/components.rs` builds `glass_surface_with_kind`, `panel_header`, `section_label`, `hairline`, `list_row_with_interactive`, `kbd`, `action_footer`, `empty_state`, `dropdown_trigger`, and `dropdown_menu`.
- `@crates/gary-shell/src/ui_lower/mod.rs` and `@crates/gary-shell/src/ui_lower/controls.rs` lower pure `UiTree` Plugin nodes to Rune elements.
- `@crates/gary-shell/src/bar_layout.rs` builds the five-section Menu Bar layout.
- `@crates/gary-launcher/src/view/mod.rs`, `@crates/gary-theme/src/view.rs`, `@crates/gary-equalizer/src/view.rs`, and `@crates/gary-camera/src/view/mod.rs` build the Gary App views.

```yaml
components:
  menu-bar:
    backgroundColor: "{colors.background}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body-md}"
    height: 32px
    padding: 10px
  menu-bar-light:
    backgroundColor: "{colors.light.background}"
    textColor: "{colors.light.on-surface}"
    typography: "{typography.body-md}"
    height: 32px
    padding: 10px
  menu-bar-item:
    backgroundColor: "{colors.surface-dim}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body-md}"
    rounded: "{rounded.sm}"
    height: 22px
    padding: 6px
  menu-bar-item-active:
    backgroundColor: "{colors.surface-container}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body-md-strong}"
    rounded: "{rounded.sm}"
    height: 22px
  panel:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.on-surface}"
    typography: "{typography.panel-title}"
    rounded: "{rounded.panel}"
    width: 296px
    padding: 14px
  panel-light:
    backgroundColor: "{colors.light.surface}"
    textColor: "{colors.light.on-surface-variant}"
    typography: "{typography.panel-title}"
    rounded: "{rounded.panel}"
    width: 296px
    padding: 14px
  osd:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.on-surface}"
    typography: "{typography.label-md}"
    rounded: "{rounded.osd}"
    width: 240px
    padding: 10px
  list-row:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body-md}"
    rounded: "{rounded.row}"
    height: 30px
    padding: 8px
  list-row-hover:
    backgroundColor: "{colors.surface-container-low}"
  list-row-selected:
    backgroundColor: "{colors.surface-container}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body-md-strong}"
    rounded: "{rounded.row}"
    height: 30px
  list-row-selected-hover:
    backgroundColor: "{colors.surface-container-highest}"
  slider-track:
    backgroundColor: "{colors.surface-container-high}"
    rounded: "{rounded.track}"
    height: 4px
  slider-thumb:
    backgroundColor: "{colors.thumb}"
    rounded: "{rounded.full}"
    size: 10px
  toggle-switch:
    backgroundColor: "{colors.surface-container-high}"
    rounded: "{rounded.curve}"
    width: 34px
    height: 20px
  segmented-control:
    backgroundColor: "{colors.surface-dim}"
    textColor: "{colors.on-surface-variant}"
    typography: "{typography.label-md}"
    rounded: "{rounded.md}"
    height: 28px
    padding: 2px
  icon-button:
    backgroundColor: "{colors.surface-container-low}"
    textColor: "{colors.on-surface-variant}"
    rounded: "{rounded.sm}"
    size: 28px
  kbd-keycap:
    backgroundColor: "{colors.surface-container-low}"
    textColor: "{colors.on-surface-variant}"
    typography: "{typography.kbd-label}"
    rounded: "{rounded.kbd}"
    padding: 5px
  status-good:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.good}"
    typography: "{typography.metric-sm}"
  status-warn:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.warn}"
    typography: "{typography.metric-sm}"
  status-error:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.error}"
    typography: "{typography.metric-sm}"
  status-good-light:
    backgroundColor: "{colors.light.surface-dim}"
    textColor: "{colors.light.good}"
    typography: "{typography.metric-sm}"
  status-warn-light:
    backgroundColor: "{colors.light.surface-dim}"
    textColor: "{colors.light.warn}"
    typography: "{typography.metric-sm}"
  status-error-light:
    backgroundColor: "{colors.light.surface-dim}"
    textColor: "{colors.light.error}"
    typography: "{typography.metric-sm}"
  launcher-surface:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.on-surface}"
    rounded: "{rounded.app}"
    width: 560px
  launcher-search:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.on-surface}"
    typography: "{typography.search-input}"
    height: 52px
    padding: 16px
  launcher-footer:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.secondary}"
    typography: "{typography.label-sm}"
    height: 32px
    padding: 16px
  equalizer-surface:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.on-surface}"
    typography: "{typography.app-title}"
    rounded: "{rounded.app}"
    width: 640px
    padding: 24px
  equalizer-node-selected:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.on-primary}"
    typography: "{typography.badge-label}"
    rounded: "{rounded.full}"
    size: 18px
  theme-caption-pill:
    backgroundColor: "{colors.surface-dim}"
    textColor: "{colors.on-surface}"
    typography: "{typography.caption-pill}"
    rounded: "{rounded.full}"
    height: 40px
    padding: 18px
```

Apply these component rules:

- **Honest interactivity.** `list_row_with_interactive` omits hover fills, press fills, hover motion, and the pointer cursor when `interactive` is `false` or `disabled` is `true`.
- **Single-line row slots.** Leading icons sit in an `18x18px` centered box. Trailing metadata caps at `120px` width (`240px` for calculator expressions in **Launcher**) with tabular numerals and truncation.
- **Control sizing.** Standard sliders are `20px` tall with a `4px` track and `10px` circular thumb. Toggle switches are `34x20px` with a `16px` thumb. Segmented controls are `28px` tall with `2px` inner padding and `6px` inner tabs.
- **Caption dots.** The **Theme Picker** caption pill renders six `9px` circular swatch dots (`red`, `yellow`, `green`, `cyan`, `blue`, and `magenta`) with a `0.5px` white border at `0.20` alpha.

## Do's and Don'ts

- **Do** build frosted Surfaces with `gary_ui::glass_surface_with_kind` (`SystemMaterial::Popover` or `SystemMaterial::Glass`).
- **Don't** apply persistent `.backdrop_blur()` on macOS Metal Surfaces; it forces `framebufferOnly = false` and pins AGX blit memory.
- **Do** wrap the outer elevation shadow outside the `SystemMaterial` element.
- **Don't** hardcode raw hex colors or unadjusted alpha text in Panels or Gary Apps; read every color from `ThemeTokens`.
- **Do** keep Panels monochromatic and ration `tokens.accent` to focus states, carets, active **Equalizer** nodes and curves, active pill borders, and the selected **Theme Picker** card.
- **Don't** add hover fills, press states, or pointer cursors to non-clickable rows.
- **Do** set `'tnum' 1` on every live numeric readout so ticking clocks, percentages, and dB values never jitter horizontally.
- **Don't** introduce secondary font families or weights outside `400`, `500`, and `600`.
- **Do** express Plugin UIs as pure `UiTree` data lowered by `gary-shell::ui_lower`, and build keyboard-heavy Gary Apps with `gary-ui` per [RFC-0201](docs/rfcs/0201-compiled-in-plugin-straitjacket.md).
- **Don't** mix Plugin presences; a Menu Bar Item never owns an OSD.
- **Do** use canonical terms from `GLOSSARY.md` in UI labels, code comments, and docs.
