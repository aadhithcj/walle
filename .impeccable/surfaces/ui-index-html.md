---
version: 1
slug: "ui-index-html"
primary_target: "ui/index.html"
related_targets: []
---

# Surface Brief: MONOLITH Control Panel

- **Scope & Mode:** `ui/index.html` — Desktop control surface (`operate` mode, code-led).
- **Audience & Task:** Windows user managing low-RAM live video wallpapers across monitors, toggling audio, syncing static desktop/lockscreen frames, configuring pause triggers, and downloading/importing videos.
- **Constraints:** User-pinned brutalist monotone UI; zero border-radius (`0px`), stark contrast, offline-safe typography (`Bahnschrift`, `Segoe UI Variable`, `Consolas`), and immediate readability of pause reason and RAM usage.

## Direction contract

- **THESIS:** An industrial architectural switchboard for live desktop wallpapers that exposes exact per-monitor playback state, pause triggers, and live memory footprint in strict monotone geometry, refusing generic blurred-glass wallpaper galleries and decorative neon cards.
- **OWN-WORLD:** Dual-polarity brutalist monotone system (`#0B0B0B` obsidian ground / `#141414` slab / `#F2F2EE` bone ink / `#9A9A94` stone secondary / `#2D2D2B` 1px structural rules, plus inverted `#ECECE8` paper polarity). Zero border-radius everywhere, `1px` exposed construction hairlines, `2px` active selection frames, inverted solid blocks (`#F2F2EE` on `#0B0B0B`) for active toggles and running states, and diagonal CSS hatch marks for paused/unloaded states.
- **STORY:** On opening, the user immediately sees their connected monitor topology, which wallpaper is active on each display, whether it is running/paused/unloaded (and why), total RAM consumed, and one-click controls to switch videos, toggle audio, sync desktop/lockscreen frames, or drop the UI to tray (`0 MB` UI RAM).
- **FIRST VIEWPORT:** Fixed `220px` left navigation rail (`MONOLITH`, Monitors, Library, Acquire, Rules & System, plus Polarity toggle and Tray Hide action) paired with a `48px` top telemetry & global-control strip (Play/Pause All, Mute/Unmute All, Power state, Daemon + Player + UI RAM readout) and a primary main workspace anchored by the proportional Monitor Topology Schematic above the selected monitor's active inspector & quick wallpaper picker.
- **FORM:** Brutalist industrial grid switchboard (pinned by brief; candidate 5 raised with `rw-centre-rail-reference-setting` 1px ruling discipline, `crouwel-grid-specimen` visible structural cell proportions, and `signals-instruments-split-flap-concourse` fixed-cell live state telemetry). `seed:b0fdbc4e501c531a`.
- **FINISH:** unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance.
