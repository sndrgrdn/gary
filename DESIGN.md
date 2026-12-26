---
version: alpha
name: Gary Carbon Glass
description: Native macOS 27.3 desktop shell design system built with Rune SystemMaterial surfaces, compiled-in obsidian/crimson dark and warm-porcelain light palettes, OKLCH surface derivation, Quartz micro-motion, and WCAG AA contrast enforcement.
---

# Gary design system

## Overview

Gary is a macOS 27.3 Apple Silicon desktop shell modeled on neutral obsidian precision, warm editorial ink, and native macOS hardware utilities. Its visual language pairs tight Panel density with monochrome chrome and a single crimson accent.

Every Surface uses the Carbon Glass treatment: a native macOS `SystemMaterial` backdrop under an OKLCH-derived vertical wash, a razor-thin `1px` outer rim, and a subtle `1px` top specular edge. Chrome stays neutral so live status, Calendar dates, and album artwork carry visual weight. Accent color appears sparingly for checked toggle switches, today's Calendar badge, focus indicators, and live states.

Gary compiles its dark and light palettes, spacing, radii, and Menu Bar layout directly into Rust (`crates/gary-config`) and derives every live color token at runtime inside `ThemeTokens::from_theme` (`crates/gary-ui/src/tokens.rs`). Rune logical points map 1:1 to `px` YAML tokens and render at 2x physical pixels on Retina Displays.

## Colors

Gary ships one compiled-in dark/light pair in `crates/gary-config/src/palette.rs` (`Palette::dark()` and `Palette::light()`), toggled live through `garyd` via `gary-theme:toggle` (`hyper+q` in `keys.toml`), with no runtime `palette.toml` or `theme.json` files.

```yaml
colors:
  primary: "#dc1f3a"
  on-primary: "#ffffff"
  background: "#0a0a0a"
  surface: "#1c1c1c"
  surface-bright: "#141414"
  surface-dim: "#0c0c0c"
  surface-elevated: "#2a2a2a"
  surface-recessed: "rgba(0, 0, 0, 0.345)"
  surface-container-low: "rgba(237, 236, 231, 0.058)"
  surface-container: "rgba(237, 236, 231, 0.090)"
  surface-container-high: "rgba(237, 236, 231, 0.098)"
  surface-container-highest: "rgba(237, 236, 231, 0.130)"
  on-surface: "#edece7"
  on-surface-variant: "rgba(237, 236, 231, 0.78)"
  secondary: "#686868"
  outline: "rgba(237, 236, 231, 0.095)"
  outline-variant: "rgba(237, 236, 231, 0.055)"
  good: "#8a9a7b"
  warn: "#c4b28a"
  error: "#ff4057"
  thumb: "#fafafa"
  light:
    primary: "#c81933"
    on-primary: "#ffffff"
    background: "#f5f4f0"
    surface: "#ffffff"
    surface-bright: "#fbfaf8"
    surface-dim: "#f5f4f0"
    surface-elevated: "#ffffff"
    surface-recessed: "rgba(20, 20, 20, 0.055)"
    on-surface: "#141414"
    on-surface-variant: "#4a4a47"
    secondary: "#6b6a65"
    good: "#2f6f46"
    warn: "#8f5b12"
    error: "#c41e35"
```

The derivation rules keep both compiled-in modes legible:

- **Mode threshold.** `ThemeTokens::from_theme` classifies a Theme as dark when `background.relative_luminance() < 0.45` and light otherwise.
- **OKLCH surface steps.** `oklch_step` derives `surface_top` (`L + 0.045`), `surface_bottom` (`L + 0.012`), and `surface_elevated` (`L + 0.145` dark, pure `#ffffff` light) from `background` in OKLCH lightness with chroma damping and sRGB gamut clamping so surface steps stay perceptually uniform with zero color cast.
- **Glass wash stops.** `glass_gradient()` paints `surface_top` to `surface_bottom` at `0.84` to `0.90` alpha in dark mode, and `0.88` to `0.94` alpha in light mode.
- **Menu Bar tint cap.** In `BarBackground::Glassy`, `crates/gary-shell/src/bar_layout.rs` clamps `theme.bar.glassy_alpha` to `0.0..=0.35` (`0.28` default) behind `SystemMaterial::Backdrop` (`CABackdropLayer` with `blur(18.0)`, `saturation(1.6)`, dark `brightness(0.54)`, light `brightness(0.54)` and `lift(0.46)`, falling back to `MacVisualEffectMaterial::UnderWindowBackground`) with a `1px` inset bottom hairline. `ThemeTokens::for_bar` enforces WCAG AA contrast across `fg`, `fg_secondary`, `fg_muted`, and status icons against the translucent bar luminance bounds, and the Shell syncs `NSApplication.appearance` to the active Theme mode.
- **Guaranteed contrast.** `ensure_alpha_contrast` checks every text and semantic status color against both gradient stops under both sRGB and Rune's linear-light alpha blending. It nudges RGB toward white or black before raising alpha so every text token stays at or above `4.6:1` (safely clearing WCAG 2.1 AA `4.5:1` after 8-bit quantization). `tokens.on_accent` automatically picks white or near-black for maximum contrast over `tokens.accent`.
- **Accent rationing.** Reserve `primary` (`tokens.accent`, crimson `#dc1f3a` dark / `#c81933` light) for checked toggle switches, today's Calendar badge, and active live indicators. Keep Panel sliders, segmented controls, and list rows monochromatic.
- **Semantic status.** Use `good`, `warn`, and `error` only for real state (connectivity, battery, destructive confirmation prompts, and audio problems).

## Typography

Gary sets all interface text in one family, `SF Pro` (`FontTheme::default().family`), with three weights (`400`, `500`, and `600`). Size, weight, and opacity carry hierarchy instead of competing typefaces.

```yaml
typography:
  app-title:
    fontFamily: SF Pro
    fontSize: 15px
    fontWeight: 600
    lineHeight: 1.25
  panel-title:
    fontFamily: SF Pro
    fontSize: 13px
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
```

Apply these rules to text and icons:

- **Tabular numerals.** Set `fontFeature: "'tnum' 1"` on every numeric readout: volume, brightness, clock, temperature, dB gain, and frequency labels.
- **Single-line truncation.** Truncate row labels, headers, and Menu Bar labels on one line with ellipses. Avoid wrapping list items.
- **Hover marquee.** When a Menu Bar label exceeds its width (`MARQUEE_CHAR_WIDTH_FACTOR = 0.54`), fade the resting right edge and scroll linearly at `44 px/s` with a `36px` gap on hover.
- **Icons.** Use native SF Symbols via `PlatformSymbolProvider` at `14px` default, `13.5px` inside `28px` icon buttons, `12.5px` (`Icon::ChevronLeft` / `Icon::ChevronRight`) inside Calendar header buttons, and `16px` inside OSDs. Center row icons in an `18x18px` slot. Use cached SVG rasterization only for `Icon::BluetoothWave`.

## Layout

Gary uses compact, fixed-width floating Surfaces anchored to Display edges or centered over the active Display. A `4px` base unit governs spacing, with tight `5px` and `10px` Panel insets for concentric corner alignment.

```yaml
spacing:
  unit: 4px
  xs: 4px
  item: 2px
  panel-outer-x: 5px
  panel-content-inset: 7px
  sm: 8px
  panel-padding-y: 10px
  md: 12px
  bar-padding-x: 14px
  lg: 16px
  xl: 24px
  bar-height: 32px
```

Each Surface family defines its own fixed geometry:

- **Menu Bar.** `32px` tall with `14px` horizontal edge padding, `2px` item gap, and `12px` section gap across five compiled-in sections (`Left`: Menu, WM; `CenterBegin`: Now Playing; `Center`: empty; `CenterEnd`: Indicators, Clock, Weather; `Right`: Agents, Audio, Bluetooth, Network, Monitor, Power). On Displays with a hardware notch, `bar_layout.rs` splits the bar into `bar.left-wing`, `bar.notch-gap`, and `bar.right-wing` inside the Reserved Menu Bar Space published by `garyd`.
- **Panels.** `5px` outer horizontal padding (`7px` inner content inset for headers and controls, edge-aligned `28px` list rows), `10px` symmetric vertical padding, `10px` vertical gap between sections, and `14px` transparent outer clearance for drop shadow bleed. Built-in Panel widths are `236px` (Menu), `256px` (Clock), `264px` (Power), `296px` (Audio, Bluetooth, Network, Monitor, Now Playing, and Weather), and `332px` (Agents).
- **OSDs.** `240px` wide with `16px` horizontal padding, `10px` vertical padding, `12px` gap between icon, track, and percentage readout, and `12px` outer shadow clearance.

## Elevation & Depth

Depth relies on native macOS materials, a razor-thin `1px` specular edge, and restrained drop shadows rather than heavy borders or stacked fills.

- **Native materials.** `gary_ui::glass_surface` applies `SystemMaterial::Popover` to Panels and OSDs. The Menu Bar uses `SystemMaterial::Backdrop` (`CABackdropLayer` with `blur(18.0)`, `saturation(1.6)`, dark `brightness(0.54)`, light `brightness(0.54)` and `lift(0.46)`, falling back to `UnderWindowBackground`) behind the `0.28` Theme tint. Never use persistent `.backdrop_blur()` on macOS Metal Surfaces; it flips `framebufferOnly = false` and pins extra GPU blit memory.
- **Carbon Glass stack.** Inside the clipped rounded container, render a `180deg` vertical gradient from `surface_top` to `surface_bottom`, a `1px` outer border in `tokens.border`, and a `1px` inner top specular highlight (`y: 1px`, white at alpha `18/255` in dark mode or `150/255` in light mode).
- **Shadow wrapper.** Place the outer elevation shadow (`0 2.5px 8px`, black at alpha `92/255` in dark mode or `34/255` in light mode) on a non-material wrapper element outside `SystemMaterial` so Rune renders the shadow without clipping.
- **Control elevation.** Use `1px` hairline dividers (`tokens.border_subtle`) to separate groups inside Panels. Add a crisp knob shadow (`0 1px 2px rgba(0, 0, 0, 0.25)`) to slider thumbs, toggle thumbs, and the elevated active tab (`tokens.surface_elevated` + `1px` rim) floating inside a dark recessed segmented track (`rgba(0, 0, 0, 0.345)` dark / `rgba(20, 20, 20, 0.055)` light).
- **Window layering.** `SurfaceLayer` and `OverlayHandle::set_macos_level` order Surfaces from back to front: **Menu Bar** at `Notch` (dropping below the System Menu Bar during top-edge reveal), and Panels and OSDs at `Overlay`.

## Shapes

Corners nest concentrically: `5px` outer inset + `6px` row radius inside a `10px` Carbon Glass Panel shell.

```yaml
rounded:
  track: 1.5px
  xs: 4px
  item: 5px
  row: 6px
  segmented: 7px
  switch: 9px
  panel: 10px
  osd: 18px
  full: 9999px
```

Follow these shape pairings:

- **Tracks and micro indicators.** Use `1.5px` radius on `3px` tall slider and progress tracks.
- **Interactive chrome.** Use `5px` for Menu Bar Items and active segmented tabs, `6px` for `28px` list rows, square icon buttons, and Calendar today badges, and `7px` for segmented tracks.
- **Containers.** Use `9px` for `32x18px` toggle switch tracks, `10px` for Panels, and `18px` for OSDs.
- **Full circles.** Use `9999px` for slider thumbs, toggle thumbs, and round icon buttons.

## Motion & Micro-interaction

Quartz micro-motion responds directly to input using Emil's strong ease-out curve (`cubic-bezier(0.23, 1, 0.32, 1)`, `gary_ui::EASE_OUT_STRONG`) with zero bounce, zero overshoot, and sub-160ms durations.

```yaml
motion:
  hover-enter:
    duration: 0ms
    delay: 0ms
    timingFunction: step-start
  hover-exit:
    duration: 75ms
    delay: 0ms
    timingFunction: cubic-bezier(0.23, 1, 0.32, 1)
  press-down:
    duration: 80ms
    delay: 0ms
    timingFunction: cubic-bezier(0.23, 1, 0.32, 1)
  press-up:
    duration: 140ms
    delay: 0ms
    timingFunction: cubic-bezier(0.23, 1, 0.32, 1)
  control-slide:
    duration: 150ms
    delay: 0ms
    timingFunction: cubic-bezier(0.23, 1, 0.32, 1)
  osd-auto-hide:
    duration: 1400ms
    delay: 0ms
    timingFunction: linear
```

Follow these motion rules:

- **Zero-lag hover enter, crisp exit.** Interactive rows, buttons, switches, segmented tabs, and Menu Bar Items snap onto hover immediately (`Anim::INSTANT`) and release over `75ms` (`hover_exit_anim()`). Never animate non-interactive rows.
- **Tactile press scale.** Buttons, Menu Bar Items, and segmented tabs scale to `0.97` on press (`0.95` on toggle switches) with `press_down_anim()` / `press_up_anim()`. Omit press scale on full-width list rows so edges stay aligned.
- **Sliding controls.** Toggle switch thumbs glide on `frame_motion(control_slide_anim())`, and active segmented tabs glide horizontally behind labels using Rune's native `.matched(...).matched_in_place().matched_motion(control_slide_anim())`. Fixed-size Panel repaints commit with `tx.animated()` so control slides run smoothly without resizing jitter.
- **Instant Panel window mount.** Panels open in fresh Rune overlay windows and render cleanly on frame 1 with zero delayed entrance lag.
- **OSD dismissal.** Hold the OSD visible for `osd-auto-hide` (`1400ms`) after a Media Key press, canceling the previous timer token and resetting on every repeat press.
- **Wheel pacing.** Accumulate precise trackpad wheel events on Menu Bar Items up to a `12px` threshold before dispatching a step event.
- **Hover-only marquee.** Keep clipped Menu Bar text static at rest and scroll linearly at `44 px/s` only while hovered.

## Voice & Content Strategy

Interface copy is part of the shell's density budget. Keep every label short enough to fit its fixed-width container without wrapping.

- **Tone.** Calm, terse, and technical. Omit exclamation marks, apologies, and conversational filler.
- **Capitalization.** Use sentence case for headings, section labels, status lines, empty states, and footer hints. Use Title Case only for product names (**Menu Bar**, and **System Menu Bar**).
- **Terminology.** Follow `@GLOSSARY.md`. Use Daemon (never server, agent, or service), Shell (never frontend, client, or bar process), Theme (never skin, stylesheet, or appearance), Display (never screen or monitor), Menu Bar Item (never widget or pill), Panel (never popover or dropdown), OSD (never HUD or popup), Gary App (never overlay or tool), Hotkey (never shortcut or keybinding), Hyper Key (never Super or Meh), Media Key (never hardware key), and Permission (never entitlement).
- **Action labels.** Name the outcome with a verb (`Open`, `Reveal`, `Copy`, `Confirm`, `Done`, `Open Settings`).
- **Empty and problem states.** State what is absent and give one next step when recovery exists: `No matching results`, `No matches`, `Connect speakers or headphones`, or `Limiter protects output below -1 dBFS`.
- **Numbers and units.** Use tabular numerals (`'tnum' 1`). Put a space before letter units (`-1 dBFS`, `0.0 dB`). Omit the space before `%` and `°C` (`25%`, `6°C`). Separate compact metadata with a middle dot (`·`), such as `Active · auto-switched per output`.

## Components

Component tokens and implementations live in these repository files:

- `@crates/gary-config/src/palette.rs`, `@crates/gary-config/src/theme.rs`, and `@crates/gary-config/src/shell.rs` compile in the dark/light palettes, Theme defaults, and Menu Bar layout.
- `@crates/gary-ui/src/tokens.rs` defines `ThemeTokens::from_theme`, `ThemeTokens::for_bar`, `glass_gradient`, and OKLCH surface derivation.
- `@crates/gary-ui/src/components.rs` builds `glass_surface`, `panel_header`, `section_label`, `hairline`, `list_row_with_interactive`, and the shared Quartz motion curves.
- `@crates/gary-shell/src/ui_lower/mod.rs` and `@crates/gary-shell/src/ui_lower/controls.rs` lower pure `UiTree` Plugin nodes to Rune elements.
- `@crates/gary-shell/src/bar_layout.rs` builds the five-section Menu Bar layout.

```yaml
components:
  menu-bar:
    backgroundColor: "{colors.background}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body-md}"
    height: 32px
    padding: 14px
  menu-bar-light:
    backgroundColor: "{colors.light.background}"
    textColor: "{colors.light.on-surface}"
    typography: "{typography.body-md}"
    height: 32px
    padding: 14px
  menu-bar-item:
    backgroundColor: "{colors.surface-dim}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body-md}"
    rounded: "{rounded.item}"
    height: 22px
    padding: 6px
  menu-bar-item-active:
    backgroundColor: "{colors.surface-container}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body-md-strong}"
    rounded: "{rounded.item}"
    height: 22px
  panel:
    backgroundColor: "{colors.surface-bright}"
    textColor: "{colors.on-surface}"
    typography: "{typography.panel-title}"
    rounded: "{rounded.panel}"
    width: 296px
    padding: 10px
  panel-light:
    backgroundColor: "{colors.light.surface}"
    textColor: "{colors.light.on-surface-variant}"
    typography: "{typography.panel-title}"
    rounded: "{rounded.panel}"
    width: 296px
    padding: 10px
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
    height: 28px
    padding: 7px
  list-row-hover:
    backgroundColor: "{colors.surface-container-low}"
  list-row-selected:
    backgroundColor: "{colors.surface-container}"
    textColor: "{colors.on-surface}"
    typography: "{typography.body-md-strong}"
    rounded: "{rounded.row}"
    height: 28px
  list-row-selected-hover:
    backgroundColor: "{colors.surface-container-highest}"
  slider-track:
    backgroundColor: "{colors.surface-container-high}"
    rounded: "{rounded.track}"
    height: 3px
  slider-thumb:
    backgroundColor: "{colors.thumb}"
    rounded: "{rounded.full}"
    size: 10px
  toggle-switch:
    backgroundColor: "{colors.primary}"
    rounded: "{rounded.switch}"
    width: 32px
    height: 18px
  segmented-control:
    backgroundColor: "{colors.surface-recessed}"
    textColor: "{colors.on-surface-variant}"
    typography: "{typography.label-md}"
    rounded: "{rounded.segmented}"
    height: 28px
    padding: 2px
  segmented-active:
    backgroundColor: "{colors.surface-elevated}"
    textColor: "{colors.on-surface}"
    rounded: "{rounded.item}"
  icon-button:
    backgroundColor: "{colors.surface-container-low}"
    textColor: "{colors.on-surface-variant}"
    rounded: "{rounded.row}"
    size: 28px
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
```

Apply these component rules:

- **Honest interactivity.** `list_row_with_interactive` omits hover fills, press fills, hover motion, and the pointer cursor when `interactive` is `false` or `disabled` is `true`.
- **Single-line row slots.** Leading icons sit in an `18x18px` centered box. Trailing metadata caps at `120px` width with tabular numerals and truncation.
- **Control sizing.** Standard sliders are `20px` tall with a `3px` track and `10px` circular thumb. Toggle switches are `32x18px` with a `14px` sliding thumb. Segmented controls are `28px` tall with `2px` inner padding and `5px` radius elevated sliding tabs.

## Do's and Don'ts

- **Do** build frosted Surfaces with `gary_ui::glass_surface` (`SystemMaterial::Popover`).
- **Don't** apply persistent `.backdrop_blur()` on macOS Metal Surfaces; it forces `framebufferOnly = false` and pins AGX blit memory.
- **Do** wrap the outer elevation shadow outside the `SystemMaterial` element.
- **Don't** hardcode raw hex colors or unadjusted alpha text in Panels or Gary Apps; read every color from `ThemeTokens`.
- **Do** keep Panels monochromatic and ration `tokens.accent` to checked toggle switches, today's Calendar badge, and active live indicators.
- **Don't** add hover fills, press states, or pointer cursors to non-clickable rows.
- **Do** set `'tnum' 1` on every live numeric readout so ticking clocks, percentages, and dB values never jitter horizontally.
- **Don't** introduce secondary font families or weights outside `400`, `500`, and `600`.
- **Do** express Plugin UIs as pure `UiTree` data lowered by `gary-shell::ui_lower`, and build keyboard-heavy Gary Apps with `gary-ui` per [RFC-0201](docs/rfcs/0201-compiled-in-plugin-straitjacket.md).
- **Don't** mix Plugin presences; a Menu Bar Item never owns an OSD.
- **Do** use canonical terms from `GLOSSARY.md` in UI labels, code comments, and docs.
