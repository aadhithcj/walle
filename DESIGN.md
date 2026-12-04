---
name: WALLE
description: Flat brutalist monotone control panel for the WALLE low-RAM Windows live wallpaper engine, where the wallpaper's own accent is the only free colour.
colors:
  accent-live: "#2563eb"
  accent-cobalt: "#2563eb"
  accent-emerald: "#059669"
  accent-violet: "#6d28d9"
  accent-amber: "#f59e0b"
  accent-rose: "#be123c"
  brand-signal-red: "#dc261e"
  dark-ground: "#0b0b0a"
  dark-surface: "#121211"
  dark-slab: "#171716"
  dark-slab-hover: "#22221f"
  dark-ink: "#f2f1ec"
  dark-ink-secondary: "#b4b2aa"
  dark-ink-muted: "#918f86"
  dark-rule-soft: "#2f2e2b"
  light-ground: "#e8e6df"
  light-surface: "#dedbd3"
  light-slab: "#f7f6f2"
  light-slab-hover: "#ffffff"
  light-ink: "#0b0b0a"
  light-ink-secondary: "#3d3c38"
  light-ink-muted: "#5c5a54"
  light-rule-soft: "#c4c1b8"
  state-live: "#2ee676"
  state-live-light: "#0f9d4a"
  state-paused: "#ffb21a"
  state-paused-light: "#a86400"
  state-error: "#ff4b3e"
  state-error-light: "#d42a1e"
typography:
  display:
    fontFamily: "Bahnschrift, Segoe UI Variable Display, sans-serif"
    fontSize: "34px"
    fontWeight: 700
    lineHeight: 1
    letterSpacing: "-0.01em"
  headline:
    fontFamily: "Bahnschrift, Segoe UI Variable Display, sans-serif"
    fontSize: "22px"
    fontWeight: 700
    lineHeight: 1.15
  title:
    fontFamily: "Bahnschrift, Segoe UI Variable Display, sans-serif"
    fontSize: "16px"
    fontWeight: 600
    lineHeight: 1.25
  body:
    fontFamily: "Segoe UI Variable Text, Segoe UI, system-ui, sans-serif"
    fontSize: "14px"
    fontWeight: 400
    lineHeight: 1.45
  label:
    fontFamily: "Segoe UI Variable Text, Segoe UI, system-ui, sans-serif"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.4
  data:
    fontFamily: "Consolas, ui-monospace, monospace"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: 1.4
    fontFeature: "tnum"
rounded:
  none: "0px"
spacing:
  xs: "8px"
  sm: "16px"
  md: "24px"
  lg: "40px"
components:
  button-primary:
    backgroundColor: "{colors.accent-live}"
    textColor: "{colors.dark-ink}"
    rounded: "{rounded.none}"
    padding: "6px 14px"
    height: "36px"
  button-secondary:
    backgroundColor: "{colors.dark-slab}"
    textColor: "{colors.dark-ink}"
    rounded: "{rounded.none}"
    padding: "6px 14px"
    height: "36px"
  button-secondary-hover:
    backgroundColor: "{colors.dark-slab-hover}"
  button-secondary-pressed:
    backgroundColor: "{colors.dark-ink}"
    textColor: "{colors.dark-ground}"
  button-ghost:
    textColor: "{colors.dark-ink}"
    rounded: "{rounded.none}"
    padding: "6px 14px"
  input-field:
    backgroundColor: "{colors.dark-ground}"
    textColor: "{colors.dark-ink}"
    rounded: "{rounded.none}"
    padding: "6px 10px"
    height: "36px"
  nav-item-active:
    backgroundColor: "{colors.dark-ink}"
    textColor: "{colors.dark-ground}"
    typography: "{typography.title}"
    padding: "10px 16px"
  switch:
    backgroundColor: "{colors.accent-live}"
    rounded: "{rounded.none}"
    width: "44px"
    height: "24px"
---

# Design System: WALLE

## Overview

**Creative North Star: "The Switchboard"**

WALLE's control panel is an industrial switchboard: square slabs, exposed 2px ink rules, and labelled switches that report exactly what each display is doing. The panel is opened for a minute, flipped, and closed back to the tray, so it is dense where state matters (the live preview, the pause reason, the RAM readout) and quiet everywhere else.

The palette is near-black and bone white in two polarities. Colour is not decoration here: the one free colour is the accent pulled live from the active wallpaper, and everything else that is coloured is a playback state. The user's moving wallpaper is the only vivid thing on screen, and the UI frames it rather than competing with it. Surfaces are flat: no shadows, no blur, no rounded corners, and hover only ever changes colour.

**Key Characteristics:**
- Zero radius everywhere; 2px ink construction lines on primary frames, 1px soft rules inside them.
- Dark (obsidian) and light (concrete) polarities with identical structure.
- One live accent taken from the wallpaper; state colours only for LIVE, PAUSED and ERROR.
- Flat, colour-only interaction: nothing lifts, scales, or casts a shadow.
- Monospace reserved for measured data (RAM, resolution, paths).

## Colors

A monotone ground of warm near-black and bone, lit by exactly one wallpaper-derived accent and three state signals.

### Primary
- **Live Wallpaper Accent** (fallback Cobalt): Computed at runtime from the primary display's wallpaper (or Windows' system accent). Fills primary buttons, checked switches, the assigned quick-switch tile, the download progress bar, focus rings and text selection. Ink on top of it is picked per accent to keep at least 4.5:1, and a darker hover shade is derived the same way.
- **Preset accents**: Cobalt, Emerald, Violet, Amber and Rose are fixed alternatives the user can pin in Settings instead of Auto.

### Secondary
- **Signal Red**: The brand mark only: the full-bleed square behind the white W in the app icon, tray icon and in-app logo. Never used for UI state.

### Neutral
- **Obsidian Ground / Surface / Slab**: Window background, rail and top bar, and framed panels in the dark polarity, stepping up in lightness only slightly so structure comes from rules, not tone.
- **Bone Ink**: Primary text and every 2px construction rule in dark mode. Active navigation and pressed toggles invert to bone-on-black.
- **Stone Secondary / Muted**: Secondary copy, field labels and units. Muted text is kept at 4.5:1 or better against its slab.
- **Soft Rule**: 1px dividers inside a frame, quiet input borders, and inactive card outlines.
- **Concrete polarity**: Paper-coloured ground and surfaces with black ink; same roles, same structure.

### State
- **Live Green**: The square in the LIVE stamp and the top-bar status mark, plus the border and icon of a successful sync.
- **Paused Amber**: The PAUSED stamp square, the pause-reason line, and the top-bar mark when everything is held.
- **Error Red**: Failed sync border and icon, missing-tool badges, the ERROR stamp.

### Named Rules
**The One Free Colour Rule.** The wallpaper accent is the only non-state colour in the UI. If something is coloured and it is not the accent, it must be reporting LIVE, PAUSED or ERROR.

**The Paired Fill Rule.** Any state that changes a fill also sets its text colour in the same rule, including on hover. A fill must never inherit ink from another state.

## Typography

**Display Font:** Bahnschrift (with Segoe UI Variable Display)
**Body Font:** Segoe UI Variable Text (with Segoe UI, system-ui)
**Data Font:** Consolas (with ui-monospace)

**Character:** Bahnschrift's DIN-like engineering grotesque gives headings and controls the voice of a labelled panel; Segoe keeps body copy native to Windows; Consolas appears only where a number is being measured. All three are installed on every Windows machine, so the panel works offline with no font loading.

### Hierarchy
- **Display** (700, 34px, line-height 1): One page title per tab (Displays, Library, Discover, Settings).
- **Headline** (700, 22px, 1.15): The active wallpaper's title in the inspector, section heads such as empty states.
- **Title** (600–700, 16–18px, 1.25): Navigation items, settings group heads, buttons (14px), "Switch wallpaper".
- **Body** (400, 14px, 1.45): Setting names and general copy.
- **Label** (400, 12px): Field labels, setting descriptions, the top-bar notice (13px). Nothing functional goes below 11px.
- **Data** (400, 12px, tabular numerals): RAM figures, resolutions, tool paths, download byte counts.

### Named Rules
**The Measured Mono Rule.** Monospace marks a measurement or a path, never a mood. Labels, buttons and headings are never set in Consolas.

## Layout

A fixed 200px left rail (wordmark, four navigation items, RAM readout, Hide to tray) beside a main column topped by a 56px bar holding the latest notice and the two global controls (Pause all, Sound). Tab content is capped at 1180px wide with 24px side padding.

The Displays tab is a two-column inspector: the 16:9 preview on the left (roughly 3:2 of the width) and the controls on the right, inside one ruled frame, with the Switch wallpaper strip below it in four columns. Library and Discover results use an auto-filling grid of cards at least 240px wide. Settings is two columns of ruled groups.

Spacing follows 8 / 16 / 24 / 40px: tight 8px gaps inside control groups, 16px between groups, 24px panel padding, and 40px before a new major block. At 1080px the inspector, settings and quick-switch strip collapse to one column (quick switch to three); below 760px the rail hides.

## Elevation & Depth

The system is completely flat. Depth comes from 2px ink frames around primary containers and a slightly lighter slab inside them, never from shadows, blur or transforms. The only overlays are the preview's state stamp and the diagonal hatching laid over a paused preview, which also turns the frame mostly greyscale.

### Named Rules
**The No-Lift Rule.** Nothing casts a shadow and nothing moves on hover. Hover, focus and selection are expressed only by colour: a lighter slab, an inked or accent border, or an inverted fill.

## Shapes

Every corner is square (0px), including inputs, swatches, switches, scrollbar thumbs and the app icon itself. Primary frames (inspector, settings groups, the link form, rail and bar edges) carry a 2px ink rule; cards, inputs and chips carry a 2px soft rule that inks on hover. Paused and empty surfaces use 45° hatching as their texture. The brand mark is a full-bleed signal-red square with a geometric white W and no border.

## Components

Blunt and exact: square, outlined, flat, and only ever shifting colour.

### Buttons
- **Shape:** Square corners (0px), 2px border, 36px minimum height, Bahnschrift 600 at 14px in sentence case.
- **Primary:** Accent fill and accent border with accent-paired ink. One per screen at most (Add videos, Get wallpaper, Use).
- **Secondary:** Slab fill with an ink border; hover lightens the slab. When pressed (Pause, Sound on), it inverts to ink fill with ground-coloured text.
- **Ghost:** Transparent with a soft border that inks on hover (Open folder, Hide to tray, Quit).
- **Text link:** Small secondary text with a 1px underline for low-stakes actions (Use on all displays, Clear, Remove).
- **Status variants:** The sync button shows success or failure with a green or red border and icon while its text stays ink on slab.

### Chips
- **Style:** Static information tags on Discover: soft 2px outline, 13px text, with a muted monospace qualifier ("4K", "720p preview").

### Cards / Containers
- **Corner Style:** Square (0px).
- **Background:** Slab on ground.
- **Shadow Strategy:** None (see Elevation & Depth).
- **Border:** 2px soft rule at rest, ink on hover; the assigned wallpaper takes an accent border and an accent caption bar.
- **Internal Padding:** 10–12px around card text; thumbnails run edge to edge at 16:9.

### Inputs / Fields
- **Style:** Ground-coloured fill, 2px soft border, 36px tall, square. Selects use a drawn chevron, not the native arrow.
- **Focus:** Border switches to the accent; no glow.
- **Range:** A 4px soft track with a square 14×22 ink thumb that turns accent on hover.
- **Switches:** 44×24 square track with a square knob; off is an outlined stone track, on is an accent fill with an accent-ink knob.

### Navigation
- **Style:** Full-width rows in Bahnschrift 600 at 16px, stone text by default, slab highlight on hover, and fully inverted ink-on-ground for the active tab. The Library item carries a monospace count. Arrow keys, Home and End move between tabs.

### Live Preview Stamp (signature)
A black tag in the preview's top-left corner holding a coloured square and a word: LIVE (green), PAUSED or PAUSED · UNLOADED (amber), ERROR (red), or IDLE. It is the single place playback state is shown on the Displays tab; when paused, the frame below it turns greyscale under diagonal hatching, and the reason appears in amber under the title.

## Do's and Don'ts

### Do:
- **Do** keep every corner at 0px and every primary frame on a 2px ink rule.
- **Do** take colour from the live wallpaper accent or a state colour, and nothing else.
- **Do** set fill and text together for every filled state, hover included, and keep text at 4.5:1 or better.
- **Do** show a piece of state once, in the place it belongs (the preview stamp for playback state).
- **Do** reveal controls only when they apply: volume only when sound is on, the pause reason only when paused, tool warnings only when a tool is missing.
- **Do** keep functional text at 11px or larger.

### Don't:
- **Don't** add shadows, blur, glows, or any hover that lifts, scales or translates.
- **Don't** round corners, use pill shapes, or put the icon inside a bordered frame.
- **Don't** use monospace for labels, headings or buttons.
- **Don't** number sections (01 / 02) or put a kicker label above a heading.
- **Don't** use Unicode glyphs or emoji as icons; draw them as SVG.
- **Don't** repeat the same status in a pill, a field and a stamp at once.
