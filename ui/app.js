(function () {
  "use strict";

  const hasIpc = Boolean(window.ipc && typeof window.ipc.postMessage === "function");

  let state = null;
  let selectedMonitorId = null;
  let activeTab = "monitors";
  let lastFailedDownload = null;
  let pendingDeleteId = null;
  let pendingQuitConfirm = false;
  let libFilter = "all"; // "all" | "favorites" | "pinned"
  let libSort = "recent"; // "recent" | "title" | "size"
  let editingPlaylistId = null; // null | "__NEW__" | playlist_id
  let editingPlaylistSelected = new Set();

  // Render keys to prevent destructive DOM wipes during 900ms telemetry updates
  let lastSwitcherKey = "";
  let lastQuickStripKey = "";
  let lastLibraryKey = "";
  let lastPlaylistsKey = "";
  let lastPreviewKey = "";
  let lastSummaryKey = "";
  let sliderTimers = {};

  function sendDebounced(key, cmd, payload, delayMs = 60) {
    clearTimeout(sliderTimers[key]);
    sliderTimers[key] = setTimeout(() => send(cmd, payload), delayMs);
  }

  function send(cmd, payload = {}) {
    if (hasIpc) {
      window.ipc.postMessage(JSON.stringify({ cmd, ...payload }));
    } else {
      handleMockCommand(cmd, payload);
    }
  }

  function thumbUrl(entry) {
    if (!entry || !entry.thumb_path) return null;
    if (!hasIpc) return entry.thumb_path;
    const fname = entry.thumb_path.split(/[\\/]/).pop();
    return `http://monolith.localhost/thumb/${encodeURIComponent(fname)}`;
  }

  function frameUrl(entry) {
    if (!entry || !entry.frame_path) return null;
    if (!hasIpc) return entry.frame_path;
    const fname = entry.frame_path.split(/[\\/]/).pop();
    return `http://monolith.localhost/frame/${encodeURIComponent(fname)}`;
  }

  function formatBytes(bytes) {
    if (!bytes) return "0 MB";
    const mb = bytes / (1024 * 1024);
    return mb >= 100 ? `${mb.toFixed(0)} MB` : `${mb.toFixed(1)} MB`;
  }

  function escapeHtml(str) {
    return String(str ?? "")
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  // Contrast-safe dynamic color tokens from any hex accent
  function hexToRgb(hex) {
    const clean = (hex || "#2563eb").replace("#", "");
    const n = parseInt(clean.length === 3 ? clean.replace(/(.)/g, "$1$1") : clean, 16);
    if (Number.isNaN(n)) return [37, 99, 235];
    return [(n >> 16) & 255, (n >> 8) & 255, n & 255];
  }

  function rgbToHex(r, g, b) {
    const clamp = (v) => Math.max(0, Math.min(255, Math.round(v)));
    return (
      "#" +
      [clamp(r), clamp(g), clamp(b)]
        .map((x) => x.toString(16).padStart(2, "0"))
        .join("")
    );
  }

  function relLuminance([r, g, b]) {
    const f = (c) => {
      const s = c / 255;
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
    };
    return 0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b);
  }

  function contrastRatio(rgb1, rgb2) {
    const l1 = relLuminance(rgb1);
    const l2 = relLuminance(rgb2);
    return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
  }

  function mixRgb([r1, g1, b1], [r2, g2, b2], t) {
    return [r1 + (r2 - r1) * t, g1 + (g2 - g1) * t, b1 + (b2 - b1) * t];
  }

  function applyDynamicAccent(hex, theme) {
    let rgb = hexToRgb(hex);
    const white = [255, 255, 255];
    const darkInk = [11, 11, 10];
    const panelBg = theme === "concrete" ? [247, 246, 242] : [23, 23, 22];

    // Pick contrasting button ink (#fff vs #0f172a) and gently adjust button fill if close to 4.5:1
    let inkRgb = contrastRatio(rgb, white) >= contrastRatio(rgb, darkInk) ? white : darkInk;
    if (contrastRatio(rgb, inkRgb) < 4.5) {
      rgb = inkRgb === white ? mixRgb(rgb, [0, 0, 0], 0.25) : mixRgb(rgb, white, 0.25);
    }
    const hoverRgb = inkRgb === white ? mixRgb(rgb, [0, 0, 0], 0.16) : mixRgb(rgb, white, 0.16);

    // Readable foreground accent for text links / soft-tinted badges (>=5.0:1 against panelBg)
    let fgRgb = rgb;
    for (let step = 0; step < 10 && contrastRatio(fgRgb, panelBg) < 5.0; step++) {
      fgRgb = theme === "concrete" ? mixRgb(fgRgb, [0, 0, 0], 0.15) : mixRgb(fgRgb, white, 0.18);
    }

    const rootStyle = document.documentElement.style;
    rootStyle.setProperty("--accent", rgbToHex(...rgb));
    rootStyle.setProperty("--accent-hover", rgbToHex(...hoverRgb));
    rootStyle.setProperty("--accent-ink", rgbToHex(...inkRgb));
    rootStyle.setProperty("--accent-fg", rgbToHex(...fgRgb));
    rootStyle.setProperty("--accent-soft", `rgba(${Math.round(rgb[0])}, ${Math.round(rgb[1])}, ${Math.round(rgb[2])}, 0.2)`);
  }

  function thumbFallbackHtml(label) {
    return `
      <div class="thumb-fallback" aria-hidden="true">
        <svg width="24" height="24" viewBox="0 0 24 24" fill="none">
          <rect x="2" y="4" width="20" height="16" rx="2" stroke="currentColor" stroke-width="1.5" />
          <path d="M9.5 8.5L16 12L9.5 15.5V8.5Z" stroke="currentColor" stroke-width="1.5" />
        </svg>
        <span>${escapeHtml(label || "VIDEO")}</span>
      </div>
    `;
  }

  function attachThumbImage(container, url, altText, fallbackLabel) {
    container.innerHTML = "";
    if (!url) {
      container.innerHTML = thumbFallbackHtml(fallbackLabel);
      return;
    }
    const img = document.createElement("img");
    img.src = url;
    img.alt = altText || "";
    img.loading = "lazy";
    img.addEventListener("error", () => {
      container.innerHTML = thumbFallbackHtml(fallbackLabel);
    });
    container.appendChild(img);
  }

  window.__monolithReceive = function (snapshot) {
    state = snapshot;
    if (!selectedMonitorId || !state.monitors.some((m) => m.id === selectedMonitorId)) {
      selectedMonitorId = state.monitors[0]?.id ?? null;
    }
    render();
  };

  function setActiveTab(tabId, focusPanel = false) {
    activeTab = tabId;
    document.querySelectorAll(".nav-btn").forEach((btn) => {
      const match = btn.dataset.tab === tabId;
      btn.classList.toggle("is-active", match);
      btn.setAttribute("aria-selected", match ? "true" : "false");
      btn.setAttribute("tabindex", match ? "0" : "-1");
    });
    let targetPanel = null;
    document.querySelectorAll(".tab-panel").forEach((panel) => {
      const match = panel.id === `tab-${tabId}`;
      panel.classList.toggle("is-active", match);
      if (match) targetPanel = panel;
    });
    if (focusPanel && targetPanel) {
      targetPanel.focus({ preventScroll: true });
    }
  }

  function render() {
    if (!state) return;

    const theme = state.config.theme === "concrete" ? "concrete" : "obsidian";
    document.documentElement.setAttribute("data-theme", theme);
    document.getElementById("theme-label").textContent =
      theme === "concrete" ? "Use dark" : "Use light";

    const accent = state.config.accent || "auto";
    document.documentElement.setAttribute("data-accent", accent);
    applyDynamicAccent(state.resolved_accent_hex || "#2563eb", theme);
    const accentNames = {
      auto: "Auto, from wallpaper",
      cobalt: "Cobalt",
      emerald: "Emerald",
      violet: "Violet",
      amber: "Amber",
      rose: "Rose",
    };
    document.getElementById("accent-mode-label").textContent = accentNames[accent] || accentNames.auto;
    document.querySelectorAll("#accent-swatches .swatch").forEach((sw) => {
      sw.classList.toggle("is-active", sw.dataset.accent === accent);
    });

    document.getElementById("nav-lib-count").textContent = String(state.library.length);
    document.getElementById("nav-pl-count").textContent = String((state.playlists || []).length);
    document.getElementById("telemetry-daemon-ram").textContent = `${state.memory.daemon_mb.toFixed(1)} MB`;
    document.getElementById("telemetry-players-ram").textContent = `${state.memory.players_mb.toFixed(1)} MB`;
    document.getElementById("telemetry-daemon-cpu").textContent = `${(state.memory.daemon_cpu_pct || 0).toFixed(1)}%`;

    document.getElementById("topbar-notice").textContent = state.last_notice || "Ready";
    const smartPill = document.getElementById("topbar-smart-pill");
    if (smartPill) {
      let pillText = "";
      if (state.auto_muted_other_audio) {
        pillText = "Auto-muted · Other audio";
      } else if (state.auto_muted_fullscreen) {
        pillText = "Auto-muted · Fullscreen";
      } else if (state.memory_pressure_critical) {
        pillText = "Low memory guard";
      } else if (state.auto_switch_slot && state.auto_switch_slot !== "off") {
        pillText = `Auto · ${state.auto_switch_slot}`;
      }
      smartPill.textContent = pillText;
      smartPill.classList.toggle("is-hidden", !pillText);
    }

    const anyPlaying = state.monitors.some((m) => m.state_code === "PLAYING");
    const anyAssigned = state.monitors.some((m) => Boolean(m.assignment.wallpaper_id));
    const statusDot = document.getElementById("global-status-mark");
    statusDot.classList.toggle("is-paused", anyAssigned && !anyPlaying);
    statusDot.classList.toggle("is-idle", !anyAssigned);

    const btnGlobalPause = document.getElementById("btn-global-pause");
    btnGlobalPause.classList.toggle("is-active", state.config.global_paused);
    btnGlobalPause.setAttribute("aria-pressed", state.config.global_paused ? "true" : "false");
    document.getElementById("label-global-pause").textContent = state.config.global_paused
      ? "Resume all"
      : "Pause all";

    const btnGlobalMute = document.getElementById("btn-global-mute");
    const soundActive = !state.config.global_muted;
    btnGlobalMute.classList.toggle("is-active", soundActive);
    btnGlobalMute.setAttribute("aria-pressed", soundActive ? "true" : "false");
    document.getElementById("label-global-mute").textContent = state.config.global_muted
      ? "Sound off"
      : "Sound on";

    renderDisplaySwitcher();
    renderInspector();
    renderLibrary();
    renderPlaylists();
    renderAcquire();
    renderRules();
  }

  function renderDisplaySwitcher() {
    const layoutSw = document.getElementById("layout-switcher");
    if (layoutSw) {
      layoutSw.classList.toggle("is-hidden", state.monitors.length <= 1);
      const mode = state.config.layout_mode || "per-monitor";
      layoutSw.querySelectorAll("[data-layout]").forEach((btn) => {
        const match = btn.dataset.layout === mode;
        btn.classList.toggle("is-active", match);
        btn.setAttribute("aria-pressed", match ? "true" : "false");
      });
    }

    const switcher = document.getElementById("display-switcher");
    if (!switcher) return;
    const mons = state.monitors;
    const hide = mons.length <= 1;
    switcher.classList.toggle("is-hidden", hide);
    if (hide) return;

    const key = JSON.stringify([selectedMonitorId, mons.map((m) => [m.id, m.label, m.state_code])]);
    if (key === lastSwitcherKey) return;
    lastSwitcherKey = key;

    switcher.innerHTML = "";
    for (const m of mons) {
      const btn = document.createElement("button");
      btn.type = "button";
      const isSelected = m.id === selectedMonitorId;
      btn.className = `display-tab-btn ${isSelected ? "is-active" : ""}`;
      btn.setAttribute("aria-pressed", isSelected ? "true" : "false");
      btn.textContent = m.label.replace(" · PRIMARY", "").replace("DISPLAY", "Display");
      btn.addEventListener("click", () => {
        selectedMonitorId = m.id;
        renderDisplaySwitcher();
        renderInspector();
        renderLibrary();
      });
      switcher.appendChild(btn);
    }
  }

  const wideLayout = window.matchMedia("(min-width: 1440px)");
  let lastDetailsKey = "";

  function renderDetails(wp) {
    const box = document.getElementById("insp-details");
    box.classList.toggle("is-hidden", !wp);
    if (!wp) return;
    const key = JSON.stringify([wp.id, wp.width, wp.height, wp.size_bytes, wp.source, wp.path]);
    if (key === lastDetailsKey) return;
    lastDetailsKey = key;

    const sourceNames = { local: "Local file", url: "Direct link", page: "Web page", "yt-dlp": "yt-dlp" };
    const fileName = wp.path.split(/[\\/]/).pop();
    const rows = [
      ["Video", wp.width && wp.height ? `${wp.width}×${wp.height}` : "Unknown"],
      ["Size", formatBytes(wp.size_bytes)],
      ["Source", sourceNames[wp.source] || wp.source],
      ["File", fileName],
    ];
    const list = document.getElementById("insp-details-list");
    list.innerHTML = rows
      .map(([k, v]) => `<dt>${k}</dt><dd title="${escapeHtml(k === "File" ? wp.path : v)}">${escapeHtml(v)}</dd>`)
      .join("");
  }

  function renderInspector() {
    const mon = state.monitors.find((m) => m.id === selectedMonitorId) || state.monitors[0];
    if (!mon) return;

    const wp = state.library.find((w) => w.id === mon.assignment.wallpaper_id);
    // Drives the preview stamp and paused hatching in CSS
    document.getElementById("monitor-inspector").dataset.state = wp ? mon.state_code : "IDLE";
    const previewBox = document.getElementById("insp-preview-box");
    const previewSrc = frameUrl(wp) || thumbUrl(wp);
    const previewKey = `${wp ? wp.id : "none"}|${previewSrc || ""}`;

    if (previewKey !== lastPreviewKey) {
      lastPreviewKey = previewKey;
      if (previewSrc) {
        attachThumbImage(previewBox, previewSrc, wp?.title || "Active wallpaper", "PREVIEW");
      } else {
        previewBox.innerHTML = `<span class="preview-empty">${wp ? "No preview frame" : "No wallpaper assigned"}</span>`;
      }
    }

    document.getElementById("insp-mon-res").textContent = `${mon.width}×${mon.height}`;
    document.getElementById("insp-mon-ram").textContent = `${mon.player_ram_mb.toFixed(1)} MB`;

    // Sync button confirmation state
    const syncBtn = document.getElementById("btn-sync-now");
    const syncLbl = document.getElementById("label-sync-now");
    const syncHint = document.getElementById("sync-hint-text");
    const syncIcon = document.getElementById("sync-btn-icon");
    const syncState = state.sync_state || "idle";

    syncBtn.classList.remove("is-synced", "is-error");
    syncBtn.disabled = !wp || syncState === "syncing";

    if (syncState === "syncing") {
      syncLbl.textContent = "Syncing…";
      syncHint.textContent = "";
      syncIcon.innerHTML = `<path d="M13.5 8A5.5 5.5 0 0 1 4.2 12M2.5 8A5.5 5.5 0 0 1 11.8 4" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" />`;
    } else if (syncState === "synced") {
      syncBtn.classList.add("is-synced");
      syncLbl.textContent = "Synced";
      syncHint.textContent = "";
      syncIcon.innerHTML = `<path d="M3 8.5L6.5 12L13 4.5" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" />`;
    } else if (syncState === "error") {
      syncBtn.classList.add("is-error");
      syncLbl.textContent = "Sync failed, retry";
      syncHint.textContent = state.sync_detail || "Couldn't update the desktop or lock screen.";
      syncIcon.innerHTML = `<path d="M8 4V9M8 12V12.2" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" />`;
    } else {
      syncLbl.textContent = "Sync desktop & lock screen";
      syncHint.textContent = "";
      syncIcon.innerHTML = `<path d="M13.5 8A5.5 5.5 0 0 1 4.2 12M2.5 8A5.5 5.5 0 0 1 11.8 4M11.8 1.8V4.3H9.3M4.2 14.2V11.7H6.7" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" />`;
    }

    document.getElementById("insp-wp-title").textContent = wp ? wp.title : "No wallpaper";
    // Only explain state when something is holding playback back
    const reason = wp && mon.pause_reason !== "RUNNING" ? mon.pause_reason : "";
    document.getElementById("insp-wp-reason").textContent = reason;

    const btnPause = document.getElementById("btn-mon-pause");
    btnPause.textContent = mon.assignment.paused_manual ? "Resume" : "Pause";
    btnPause.setAttribute("aria-pressed", mon.assignment.paused_manual ? "true" : "false");
    btnPause.disabled = !wp;

    const btnMute = document.getElementById("btn-mon-mute");
    btnMute.textContent = mon.assignment.muted ? "Sound off" : "Sound on";
    btnMute.setAttribute("aria-pressed", !mon.assignment.muted ? "true" : "false");
    btnMute.disabled = !wp;
    document.getElementById("field-volume").classList.toggle("is-hidden", mon.assignment.muted);

    document.getElementById("btn-mon-apply-all").disabled = !wp;
    document.getElementById("btn-mon-clear").disabled = !wp;

    const volSlider = document.getElementById("insp-volume");
    volSlider.disabled = !wp;
    if (document.activeElement !== volSlider) {
      volSlider.value = String(mon.assignment.volume ?? 60);
      document.getElementById("insp-vol-val").textContent = String(mon.assignment.volume ?? 60);
    }

    const scaleSel = document.getElementById("insp-scale");
    scaleSel.disabled = !wp;
    if (document.activeElement !== scaleSel) {
      scaleSel.value = mon.assignment.scale_mode || "cover";
    }

    const a = mon.assignment;
    const spd = a.playback_speed ?? 1.0;
    const bri = a.brightness ?? 0;
    const con = a.contrast ?? 0;
    const sat = a.saturation ?? 0;
    const hue = a.hue ?? 0;
    const shp = a.sharpness ?? 0;
    const rot = a.rotation ?? 0;
    const isCustomVisual =
      Math.abs(spd - 1.0) >= 0.01 || bri !== 0 || con !== 0 || sat !== 0 || hue !== 0 || shp !== 0 || rot !== 0;

    document.getElementById("visual-active-badge").textContent = isCustomVisual ? "Modified" : "Default";
    const syncSlider = (id, lblId, val, fmt = (v) => String(v)) => {
      const el = document.getElementById(id);
      if (!el) return;
      el.disabled = !wp;
      if (document.activeElement !== el) {
        el.value = String(val);
        document.getElementById(lblId).textContent = fmt(val);
      }
    };
    syncSlider("insp-speed", "insp-speed-val", spd, (v) => `${Number(v).toFixed(2)}×`);
    syncSlider("insp-brightness", "insp-bright-val", bri);
    syncSlider("insp-contrast", "insp-contrast-val", con);
    syncSlider("insp-saturation", "insp-sat-val", sat);
    syncSlider("insp-hue", "insp-hue-val", hue);
    syncSlider("insp-sharpness", "insp-sharp-val", shp);
    const rotEl = document.getElementById("insp-rotation");
    rotEl.disabled = !wp;
    if (document.activeElement !== rotEl) {
      rotEl.value = String(rot);
    }
    document.getElementById("btn-reset-visuals").disabled = !wp || !isCustomVisual;
    document.getElementById("btn-mon-prev").disabled = state.library.length < 2;
    document.getElementById("btn-mon-next").disabled = state.library.length < 2;

    renderDetails(wp);

    const strip = document.getElementById("quick-library-strip");
    // Wide windows show the whole library in the side column
    const maxQuick = wideLayout.matches ? Infinity : window.innerWidth > 1080 ? 4 : 3;
    const stripItems = state.library.slice(0, maxQuick);
    const stripKey = JSON.stringify([
      mon.id,
      mon.assignment.wallpaper_id,
      stripItems.map((i) => [i.id, i.title, i.thumb_path]),
    ]);
    if (stripKey === lastQuickStripKey) return;
    lastQuickStripKey = stripKey;

    if (!state.library.length) {
      strip.innerHTML = `
        <div class="quick-empty-actions">
          <button class="btn btn-primary" type="button" id="quick-empty-import">Add videos</button>
          <button class="btn btn-ghost" type="button" id="quick-empty-acquire">Get from a site</button>
        </div>
      `;
      document.getElementById("quick-empty-import")?.addEventListener("click", () => {
        send("import_local_files");
      });
      document.getElementById("quick-empty-acquire")?.addEventListener("click", () => {
        setActiveTab("acquire", true);
      });
      return;
    }

    strip.innerHTML = "";
    for (const item of stripItems) {
      const assigned = mon.assignment.wallpaper_id === item.id;
      const tUrl = thumbUrl(item);
      const tile = document.createElement("button");
      tile.type = "button";
      tile.className = `quick-tile ${assigned ? "is-assigned" : ""}`;
      tile.setAttribute("aria-pressed", assigned ? "true" : "false");

      const thumbDiv = document.createElement("div");
      thumbDiv.className = "quick-tile-thumb";
      attachThumbImage(thumbDiv, tUrl, item.title, item.width && item.height ? `${item.width}×${item.height}` : "VIDEO");

      const nameSpan = document.createElement("span");
      nameSpan.className = "quick-tile-name";
      nameSpan.textContent = item.title;

      tile.appendChild(thumbDiv);
      tile.appendChild(nameSpan);
      tile.addEventListener("click", () => {
        send("assign_wallpaper", {
          monitor_id: mon.id,
          wallpaper_id: item.id,
        });
      });
      strip.appendChild(tile);
    }
  }

  function renderLibrary() {
    const grid = document.getElementById("library-grid");
    const q = (document.getElementById("lib-search").value || "").trim().toLowerCase();

    document.querySelectorAll("#lib-filter-bar [data-filter]").forEach((btn) => {
      const active = btn.dataset.filter === libFilter;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-pressed", active ? "true" : "false");
    });

    const filtered = state.library.filter((item) => {
      if (libFilter === "favorites" && !item.favorite) return false;
      if (libFilter === "pinned" && !item.pinned) return false;
      if (!q) return true;
      return item.title.toLowerCase().includes(q) || item.path.toLowerCase().includes(q);
    });

    const items = filtered.slice().sort((a, b) => {
      if (Boolean(a.pinned) !== Boolean(b.pinned)) return a.pinned ? -1 : 1;
      if (libSort === "title") return a.title.localeCompare(b.title);
      if (libSort === "size") return (b.size_bytes || 0) - (a.size_bytes || 0);
      return (b.added_at || 0) - (a.added_at || 0);
    });

    document.getElementById("lib-count-label").textContent = `${items.length} item${items.length === 1 ? "" : "s"}`;

    const targetMon = state.monitors.find((m) => m.id === selectedMonitorId) || state.monitors[0];
    const libKey = JSON.stringify([
      q,
      libFilter,
      libSort,
      targetMon ? targetMon.id : null,
      pendingDeleteId,
      items.map((i) => [i.id, i.title, i.thumb_path, i.width, i.height, i.size_bytes, i.source, i.media_kind, i.favorite, i.pinned]),
    ]);
    if (libKey === lastLibraryKey) return;
    lastLibraryKey = libKey;

    if (!items.length) {
      grid.innerHTML = `
        <div class="empty-state" style="grid-column: 1 / -1;">
          <h3>${state.library.length ? "Nothing matches" : "No wallpapers yet"}</h3>
          <p>${
            state.library.length
              ? "Try a different filter or clear search."
              : "Add MP4, MKV, WebM, GIF, or image files, or download loops."
          }</p>
          <div class="quick-empty-actions">
            <button class="btn btn-primary" type="button" id="empty-lib-add">Add media</button>
            <button class="btn btn-ghost" type="button" id="empty-lib-acquire">Get from a site</button>
          </div>
        </div>
      `;
      document.getElementById("empty-lib-add")?.addEventListener("click", () => {
        send("import_local_files");
      });
      document.getElementById("empty-lib-acquire")?.addEventListener("click", () => {
        setActiveTab("acquire", true);
      });
      return;
    }

    grid.innerHTML = "";
    const multiMon = state.monitors.length > 1;
    const shortMonLabel = targetMon && multiMon
      ? targetMon.label.replace(" · PRIMARY", "").replace("DISPLAY", "display")
      : "";

    for (const item of items) {
      const tUrl = thumbUrl(item);
      const kindLabel = (item.media_kind || "video").toUpperCase();
      const resText = item.width && item.height ? `${item.width}×${item.height}` : kindLabel;
      const isConfirming = pendingDeleteId === item.id;
      const isDownloaded = item.source !== "local";

      const card = document.createElement("article");
      card.className = "media-card";

      const thumbDiv = document.createElement("div");
      thumbDiv.className = "media-thumb";
      attachThumbImage(thumbDiv, tUrl, item.title, resText);

      const badges = document.createElement("div");
      badges.className = "card-badges";
      badges.innerHTML = `
        <button class="icon-toggle ${item.pinned ? "is-active" : ""}" data-badge="pin" type="button" title="Pin to top" aria-pressed="${item.pinned ? "true" : "false"}">↑</button>
        <button class="icon-toggle ${item.favorite ? "is-active" : ""}" data-badge="fav" type="button" title="Favorite" aria-pressed="${item.favorite ? "true" : "false"}">★</button>
      `;
      badges.querySelector('[data-badge="pin"]').addEventListener("click", (e) => {
        e.stopPropagation();
        send("toggle_pin", { id: item.id });
      });
      badges.querySelector('[data-badge="fav"]').addEventListener("click", (e) => {
        e.stopPropagation();
        send("toggle_favorite", { id: item.id });
      });
      thumbDiv.appendChild(badges);

      const body = document.createElement("div");
      body.className = "media-body";
      body.innerHTML = `
        <h3 class="media-title" title="${escapeHtml(item.path)}">${escapeHtml(item.title)}</h3>
        <div class="media-meta">${resText} · ${formatBytes(item.size_bytes)} · ${escapeHtml(kindLabel)}</div>
        <div class="media-actions">
          ${
            isConfirming
              ? `
                <button class="btn btn-secondary" data-act="confirm-del" type="button">${isDownloaded ? "Delete file" : "Remove"}</button>
                <button class="link-btn" data-act="cancel-del" type="button">Cancel</button>
              `
              : `
                <button class="btn btn-primary" data-act="set-sel" type="button">${shortMonLabel ? `Use on ${escapeHtml(shortMonLabel)}` : "Use"}</button>
                <button class="link-btn" data-act="del" type="button">${isDownloaded ? "Delete" : "Remove"}</button>
              `
          }
        </div>
      `;

      if (isConfirming) {
        body.querySelector('[data-act="confirm-del"]').addEventListener("click", () => {
          pendingDeleteId = null;
          send("delete_wallpaper", { id: item.id, delete_file: isDownloaded });
        });
        body.querySelector('[data-act="cancel-del"]').addEventListener("click", () => {
          pendingDeleteId = null;
          renderLibrary();
        });
      } else {
        body.querySelector('[data-act="set-sel"]').addEventListener("click", () => {
          if (targetMon) {
            send("assign_wallpaper", { monitor_id: targetMon.id, wallpaper_id: item.id });
            setActiveTab("monitors", true);
          }
        });
        body.querySelector('[data-act="del"]').addEventListener("click", () => {
          pendingDeleteId = item.id;
          renderLibrary();
        });
      }

      card.appendChild(thumbDiv);
      card.appendChild(body);
      grid.appendChild(card);
    }
  }

  function renderAcquire() {
    const mpvBadge = document.getElementById("badge-mpv");
    // Only surface tools when something is missing
    mpvBadge.textContent = "mpv not found: playback disabled";
    mpvBadge.classList.toggle("is-hidden", state.tools.mpv_found);

    const ytBadge = document.getElementById("badge-ytdlp");
    ytBadge.textContent = "yt-dlp not found: direct video links only";
    ytBadge.classList.toggle("is-hidden", state.tools.ytdlp_found);

    const dlBtn = document.getElementById("btn-download-url");
    const dlBox = document.getElementById("dl-progress-box");
    const dlErrActions = document.getElementById("dl-error-actions");
    const dl = state.download;

    dlBtn.disabled = Boolean(dl && dl.active);

    if (dl && (dl.active || dl.error)) {
      dlBox.classList.remove("is-hidden");
      document.getElementById("dl-title-active").textContent = dl.error
        ? `Download failed: ${dl.error}`
        : `Downloading: ${dl.title}`;
      document.getElementById("dl-detail-active").textContent = dl.error
        ? "Error"
        : `${dl.progress_pct.toFixed(0)}% · ${dl.detail}`;
      document.getElementById("dl-progress-fill").style.width = `${dl.error ? 0 : dl.progress_pct}%`;
      dlErrActions.classList.toggle("is-hidden", !dl.error);
    } else {
      dlBox.classList.add("is-hidden");
      dlErrActions.classList.add("is-hidden");
    }

  }

  function formatInterval(secs) {
    if (!secs) return "Manual only";
    if (secs < 60) return `Every ${secs}s`;
    if (secs < 3600) return `Every ${Math.round(secs / 60)}m`;
    return `Every ${Math.round(secs / 3600)}h`;
  }

  function renderPlaylists() {
    const listEl = document.getElementById("playlist-list");
    const editorEl = document.getElementById("playlist-editor");
    if (!listEl || !editorEl) return;

    const playlists = state.playlists || [];
    const targetMon = state.monitors.find((m) => m.id === selectedMonitorId) || state.monitors[0];
    const activePlId = targetMon?.assignment?.playlist_id || null;

    // Auto-Switch section
    const c = state.config;
    const modeSel = document.getElementById("cfg-autoswitch-mode");
    if (document.activeElement !== modeSel) {
      modeSel.value = c.auto_switch_mode || "off";
    }
    document.getElementById("row-autoswitch-hours").classList.toggle("is-hidden", (c.auto_switch_mode || "off") !== "schedule");
    if (document.activeElement !== document.getElementById("cfg-day-hour")) {
      document.getElementById("cfg-day-hour").value = String(c.auto_switch_day_hour ?? 6);
    }
    if (document.activeElement !== document.getElementById("cfg-night-hour")) {
      document.getElementById("cfg-night-hour").value = String(c.auto_switch_night_hour ?? 18);
    }

    const daySel = document.getElementById("cfg-autoswitch-day");
    const nightSel = document.getElementById("cfg-autoswitch-night");
    const key = JSON.stringify([
      playlists,
      activePlId,
      targetMon?.id,
      editingPlaylistId,
      Array.from(editingPlaylistSelected),
      state.library.map((w) => [w.id, w.title]),
      c.auto_switch_day_id,
      c.auto_switch_night_id,
    ]);
    if (key === lastPlaylistsKey) return;
    lastPlaylistsKey = key;

    const buildOptions = (sel, current) => {
      sel.innerHTML = `<option value="">None</option>` +
        state.library.map((w) => `<option value="${escapeHtml(w.id)}">${escapeHtml(w.title)}</option>`).join("");
      sel.value = current || "";
    };
    if (document.activeElement !== daySel) buildOptions(daySel, c.auto_switch_day_id);
    if (document.activeElement !== nightSel) buildOptions(nightSel, c.auto_switch_night_id);

    if (!playlists.length && !editingPlaylistId) {
      listEl.innerHTML = `
        <div class="empty-state">
          <h3>No playlists yet</h3>
          <p>Group wallpapers into a timed rotation queue with optional shuffle.</p>
          <button class="btn btn-primary" type="button" id="empty-pl-new">Create playlist</button>
        </div>
      `;
      document.getElementById("empty-pl-new")?.addEventListener("click", () => {
        openPlaylistEditor(null);
      });
    } else {
      listEl.innerHTML = "";
      for (const pl of playlists) {
        const card = document.createElement("article");
        card.className = `playlist-card ${activePlId === pl.id ? "is-active" : ""}`;
        card.innerHTML = `
          <div class="playlist-card-head">
            <h3>${escapeHtml(pl.name)}</h3>
            <span class="playlist-card-meta">${pl.items.length} item${pl.items.length === 1 ? "" : "s"} · ${formatInterval(pl.interval_secs)}${pl.shuffle ? " · Shuffle" : ""}</span>
          </div>
          <div class="media-actions">
            <button class="btn btn-primary" data-pl-act="apply" type="button">${activePlId === pl.id ? "Restart" : "Play"}</button>
            <button class="btn btn-secondary" data-pl-act="apply-all" type="button">All displays</button>
            <button class="link-btn" data-pl-act="edit" type="button">Edit</button>
            <button class="link-btn" data-pl-act="delete" type="button">Delete</button>
          </div>
        `;
        card.querySelector('[data-pl-act="apply"]').addEventListener("click", () => {
          if (targetMon) send("assign_playlist", { monitor_id: targetMon.id, playlist_id: pl.id });
        });
        card.querySelector('[data-pl-act="apply-all"]').addEventListener("click", () => {
          send("assign_playlist", { monitor_id: "__ALL__", playlist_id: pl.id });
        });
        card.querySelector('[data-pl-act="edit"]').addEventListener("click", () => {
          openPlaylistEditor(pl);
        });
        card.querySelector('[data-pl-act="delete"]').addEventListener("click", () => {
          send("delete_playlist", { id: pl.id });
        });
        listEl.appendChild(card);
      }
    }

    editorEl.classList.toggle("is-hidden", !editingPlaylistId);
    if (editingPlaylistId) {
      renderPlaylistPicker();
    }
  }

  function openPlaylistEditor(pl) {
    editingPlaylistId = pl ? pl.id : "__NEW__";
    document.getElementById("pl-editor-title").textContent = pl ? `Edit "${pl.name}"` : "Create playlist";
    document.getElementById("pl-name-input").value = pl ? pl.name : "";
    document.getElementById("pl-interval-select").value = String(pl ? pl.interval_secs : 300);
    document.getElementById("pl-shuffle-check").checked = Boolean(pl && pl.shuffle);
    editingPlaylistSelected = new Set(pl ? pl.items : state.library.slice(0, 4).map((w) => w.id));
    lastPlaylistsKey = "";
    renderPlaylists();
  }

  function renderPlaylistPicker() {
    const picker = document.getElementById("pl-item-picker");
    document.getElementById("pl-selected-count").textContent = String(editingPlaylistSelected.size);
    if (!state.library.length) {
      picker.innerHTML = `<div class="preview-empty">Add wallpapers to your Library first.</div>`;
      return;
    }
    picker.innerHTML = "";
    for (const item of state.library) {
      const row = document.createElement("label");
      row.className = "pl-picker-row";
      const checked = editingPlaylistSelected.has(item.id);
      row.innerHTML = `<input type="checkbox" ${checked ? "checked" : ""} /> <span>${escapeHtml(item.title)}</span>`;
      row.querySelector("input").addEventListener("change", (e) => {
        if (e.target.checked) editingPlaylistSelected.add(item.id);
        else editingPlaylistSelected.delete(item.id);
        document.getElementById("pl-selected-count").textContent = String(editingPlaylistSelected.size);
      });
      picker.appendChild(row);
    }
  }

  function renderRules() {
    const c = state.config;
    document.getElementById("cfg-pause-fullscreen").checked = Boolean(c.pause_on_fullscreen);
    document.getElementById("cfg-pause-maximized").checked = Boolean(c.pause_on_maximized);
    document.getElementById("cfg-pause-covered").checked = Boolean(c.pause_on_covered);
    document.getElementById("cfg-pause-lock-display").checked = Boolean(c.pause_on_lock_or_display_off);
    document.getElementById("cfg-pause-battery").checked = Boolean(c.pause_on_battery);
    document.getElementById("cfg-pause-saver").checked = Boolean(c.pause_on_battery_saver);
    document.getElementById("cfg-reduce-battery").checked = Boolean(c.reduce_motion_on_battery);
    document.getElementById("cfg-aggressive-ram").checked = Boolean(c.aggressive_low_ram);
    document.getElementById("cfg-low-mem").checked = Boolean(c.low_memory_guard);
    document.getElementById("cfg-hwdec").checked = Boolean(c.hw_decode);
    if (document.activeElement !== document.getElementById("cfg-fps-cap")) {
      document.getElementById("cfg-fps-cap").value = String(c.fps_cap || 0);
    }
    document.getElementById("cfg-automute-fullscreen").checked = Boolean(c.auto_mute_fullscreen);
    document.getElementById("cfg-automute-other").checked = Boolean(c.auto_mute_other_audio);
    document.getElementById("cfg-global-hotkeys").checked = Boolean(c.global_hotkeys);
    document.getElementById("cfg-sync-desktop").checked = Boolean(c.sync_desktop);
    document.getElementById("cfg-sync-lockscreen").checked = Boolean(c.sync_lockscreen);
    if (document.activeElement !== document.getElementById("cfg-sync-seconds")) {
      document.getElementById("cfg-sync-seconds").value = String(c.sync_frame_seconds ?? 1.5);
    }
    document.getElementById("cfg-restore-quit").checked = Boolean(c.restore_wallpaper_on_quit);
    document.getElementById("cfg-autostart").checked = Boolean(c.start_with_windows);
    document.getElementById("cfg-start-min").checked = Boolean(c.start_minimized);
    document.getElementById("cfg-keyboard-sync").checked = Boolean(c.keyboard_sync);
    document.getElementById("kbd-status").textContent = state.keyboard_available
      ? (state.keyboard_status || "OFF")
      : "Not detected";
    document.getElementById("sys-mpv-path").textContent = state.tools.mpv_path || "Not detected";
    document.getElementById("sys-ytdlp-path").textContent = state.tools.ytdlp_path || "Not detected";

    const chipsBox = document.getElementById("pause-apps-chips");
    if (chipsBox) {
      const apps = c.pause_apps || [];
      chipsBox.innerHTML = "";
      for (const app of apps) {
        const chip = document.createElement("button");
        chip.type = "button";
        chip.className = "pause-chip";
        chip.title = "Remove from pause list";
        chip.textContent = `${app} ×`;
        chip.addEventListener("click", () => {
          send("update_settings", { pause_apps: apps.filter((x) => x !== app) });
        });
        chipsBox.appendChild(chip);
      }
      for (const suggest of ["obs64.exe", "code.exe", "premiere.exe"]) {
        if (!apps.includes(suggest)) {
          const s = document.createElement("button");
          s.type = "button";
          s.className = "pause-chip is-suggest";
          s.title = `Add ${suggest}`;
          s.textContent = `+ ${suggest}`;
          s.addEventListener("click", () => {
            send("update_settings", { pause_apps: [...apps, suggest] });
          });
          chipsBox.appendChild(s);
        }
      }
    }
  }

  function renderQuitControls() {
    const wrap = document.getElementById("quit-action-wrap");
    if (!pendingQuitConfirm) {
      wrap.innerHTML = `<button class="btn btn-ghost" id="btn-quit-daemon" type="button">Quit WALLE</button>`;
      document.getElementById("btn-quit-daemon").addEventListener("click", () => {
        pendingQuitConfirm = true;
        renderQuitControls();
      });
    } else {
      wrap.innerHTML = `
        <button class="btn btn-secondary" id="btn-quit-confirm" type="button">Stop wallpapers and quit</button>
        <button class="link-btn" id="btn-quit-cancel" type="button">Cancel</button>
      `;
      document.getElementById("btn-quit-confirm").addEventListener("click", () => {
        send("quit_app");
      });
      document.getElementById("btn-quit-cancel").addEventListener("click", () => {
        pendingQuitConfirm = false;
        renderQuitControls();
      });
    }
  }

  function bindEvents() {
    const navButtons = Array.from(document.querySelectorAll(".nav-btn"));
    navButtons.forEach((btn, idx) => {
      btn.addEventListener("click", () => setActiveTab(btn.dataset.tab, false));
      btn.addEventListener("keydown", (e) => {
        let nextIdx = null;
        if (e.key === "ArrowDown" || e.key === "ArrowRight") {
          nextIdx = (idx + 1) % navButtons.length;
        } else if (e.key === "ArrowUp" || e.key === "ArrowLeft") {
          nextIdx = (idx - 1 + navButtons.length) % navButtons.length;
        } else if (e.key === "Home") {
          nextIdx = 0;
        } else if (e.key === "End") {
          nextIdx = navButtons.length - 1;
        }
        if (nextIdx !== null) {
          e.preventDefault();
          navButtons[nextIdx].focus();
          setActiveTab(navButtons[nextIdx].dataset.tab, false);
        }
      });
    });

    document.getElementById("accent-swatches").addEventListener("click", (e) => {
      const sw = e.target.closest(".swatch");
      if (!sw) return;
      send("update_settings", { accent: sw.dataset.accent });
    });

    document.getElementById("btn-theme-toggle").addEventListener("click", () => {
      const next = state?.config.theme === "concrete" ? "obsidian" : "concrete";
      send("update_settings", { theme: next });
    });

    document.getElementById("btn-hide-tray").addEventListener("click", () => {
      send("hide_to_tray");
    });

    document.getElementById("btn-global-pause").addEventListener("click", () => {
      send("update_settings", { global_paused: !state?.config.global_paused });
    });

    document.getElementById("btn-global-mute").addEventListener("click", () => {
      send("update_settings", { global_muted: !state?.config.global_muted });
    });

    document.getElementById("btn-sync-now").addEventListener("click", () => {
      if (state) {
        state.sync_state = "syncing";
        renderInspector();
      }
      send("sync_frames_now");
    });

    document.getElementById("btn-import-quick").addEventListener("click", () => send("import_local_files"));
    document.getElementById("btn-import-files").addEventListener("click", () => send("import_local_files"));
    document.getElementById("btn-open-folder").addEventListener("click", () => send("open_data_folder"));
    document.getElementById("btn-goto-library").addEventListener("click", () => setActiveTab("library", true));
    document.getElementById("lib-search").addEventListener("input", renderLibrary);
    document.getElementById("lib-sort").addEventListener("change", (e) => {
      libSort = e.target.value;
      renderLibrary();
    });
    document.getElementById("lib-filter-bar").addEventListener("click", (e) => {
      const btn = e.target.closest("[data-filter]");
      if (!btn) return;
      libFilter = btn.dataset.filter;
      renderLibrary();
    });

    document.getElementById("layout-switcher")?.addEventListener("click", (e) => {
      const btn = e.target.closest("[data-layout]");
      if (!btn) return;
      send("update_settings", { layout_mode: btn.dataset.layout });
    });

    document.getElementById("btn-mon-prev").addEventListener("click", () => send("prev_wallpaper"));
    document.getElementById("btn-mon-next").addEventListener("click", () => send("next_wallpaper"));
    document.getElementById("btn-pl-prev").addEventListener("click", () => send("prev_wallpaper"));
    document.getElementById("btn-pl-next").addEventListener("click", () => send("next_wallpaper"));
    document.getElementById("btn-pl-new").addEventListener("click", () => openPlaylistEditor(null));
    document.getElementById("btn-pl-cancel").addEventListener("click", () => {
      editingPlaylistId = null;
      lastPlaylistsKey = "";
      renderPlaylists();
    });
    document.getElementById("playlist-editor").addEventListener("submit", (e) => {
      e.preventDefault();
      const name = document.getElementById("pl-name-input").value.trim();
      const interval_secs = Number(document.getElementById("pl-interval-select").value) || 0;
      const shuffle = document.getElementById("pl-shuffle-check").checked;
      send("save_playlist", {
        id: editingPlaylistId === "__NEW__" ? null : editingPlaylistId,
        name,
        items: Array.from(editingPlaylistSelected),
        interval_secs,
        shuffle,
      });
      editingPlaylistId = null;
      lastPlaylistsKey = "";
    });

    document.getElementById("cfg-autoswitch-mode").addEventListener("change", (e) => {
      send("update_settings", { auto_switch_mode: e.target.value });
    });
    document.getElementById("cfg-autoswitch-day").addEventListener("change", (e) => {
      send("update_settings", { auto_switch_day_id: e.target.value || null });
    });
    document.getElementById("cfg-autoswitch-night").addEventListener("change", (e) => {
      send("update_settings", { auto_switch_night_id: e.target.value || null });
    });
    document.getElementById("cfg-day-hour").addEventListener("change", (e) => {
      send("update_settings", { auto_switch_day_hour: Number(e.target.value) || 0 });
    });
    document.getElementById("cfg-night-hour").addEventListener("change", (e) => {
      send("update_settings", { auto_switch_night_hour: Number(e.target.value) || 0 });
    });

    const addPauseApp = () => {
      const inp = document.getElementById("cfg-pause-app-input");
      const val = inp.value.trim().toLowerCase();
      if (!val) return;
      const normalized = val.endsWith(".exe") ? val : `${val}.exe`;
      const cur = state?.config?.pause_apps || [];
      if (!cur.includes(normalized)) {
        send("update_settings", { pause_apps: [...cur, normalized] });
      }
      inp.value = "";
    };
    document.getElementById("btn-add-pause-app").addEventListener("click", addPauseApp);
    document.getElementById("cfg-pause-app-input").addEventListener("keydown", (e) => {
      if (e.key === "Enter") {
        e.preventDefault();
        addPauseApp();
      }
    });

    const bindMonSlider = (id, lblId, key, fmt = (v) => String(v), numFn = Number) => {
      const el = document.getElementById(id);
      if (!el) return;
      el.addEventListener("input", (e) => {
        document.getElementById(lblId).textContent = fmt(e.target.value);
        const mon = state?.monitors.find((m) => m.id === selectedMonitorId);
        if (mon) sendDebounced(id, "update_monitor", { monitor_id: mon.id, [key]: numFn(e.target.value) });
      });
    };
    bindMonSlider("insp-speed", "insp-speed-val", "playback_speed", (v) => `${Number(v).toFixed(2)}×`, Number);
    bindMonSlider("insp-brightness", "insp-bright-val", "brightness", (v) => String(v), Math.round);
    bindMonSlider("insp-contrast", "insp-contrast-val", "contrast", (v) => String(v), Math.round);
    bindMonSlider("insp-saturation", "insp-sat-val", "saturation", (v) => String(v), Math.round);
    bindMonSlider("insp-hue", "insp-hue-val", "hue", (v) => String(v), Math.round);
    bindMonSlider("insp-sharpness", "insp-sharp-val", "sharpness", (v) => String(v), Math.round);
    document.getElementById("insp-rotation").addEventListener("change", (e) => {
      const mon = state?.monitors.find((m) => m.id === selectedMonitorId);
      if (mon) send("update_monitor", { monitor_id: mon.id, rotation: Number(e.target.value) });
    });
    document.getElementById("btn-reset-visuals").addEventListener("click", () => {
      const mon = state?.monitors.find((m) => m.id === selectedMonitorId);
      if (mon) send("reset_monitor_visuals", { monitor_id: mon.id });
    });

    document.getElementById("btn-mon-pause").addEventListener("click", () => {
      const mon = state?.monitors.find((m) => m.id === selectedMonitorId);
      if (mon) send("update_monitor", { monitor_id: mon.id, paused_manual: !mon.assignment.paused_manual });
    });

    document.getElementById("btn-mon-mute").addEventListener("click", () => {
      const mon = state?.monitors.find((m) => m.id === selectedMonitorId);
      if (mon) send("update_monitor", { monitor_id: mon.id, muted: !mon.assignment.muted });
    });

    document.getElementById("btn-mon-apply-all").addEventListener("click", () => {
      const mon = state?.monitors.find((m) => m.id === selectedMonitorId);
      if (mon?.assignment.wallpaper_id) {
        send("assign_wallpaper", { monitor_id: "__ALL__", wallpaper_id: mon.assignment.wallpaper_id });
      }
    });

    document.getElementById("btn-mon-clear").addEventListener("click", () => {
      const mon = state?.monitors.find((m) => m.id === selectedMonitorId);
      if (mon) send("assign_wallpaper", { monitor_id: mon.id, wallpaper_id: null });
    });

    document.getElementById("insp-volume").addEventListener("input", (e) => {
      document.getElementById("insp-vol-val").textContent = e.target.value;
    });
    document.getElementById("insp-volume").addEventListener("change", (e) => {
      const mon = state?.monitors.find((m) => m.id === selectedMonitorId);
      if (mon) send("update_monitor", { monitor_id: mon.id, volume: Number(e.target.value) });
    });
    document.getElementById("insp-scale").addEventListener("change", (e) => {
      const mon = state?.monitors.find((m) => m.id === selectedMonitorId);
      if (mon) send("update_monitor", { monitor_id: mon.id, scale_mode: e.target.value });
    });

    document.getElementById("url-download-form").addEventListener("submit", (e) => {
      e.preventDefault();
      if (state?.download?.active) return;
      const url = document.getElementById("dl-url-input").value.trim();
      const title = document.getElementById("dl-title-input").value.trim() || null;
      if (url) {
        lastFailedDownload = { url, title };
        send("download_url", { url, title });
        e.target.reset();
      }
    });

    document.getElementById("btn-dl-retry").addEventListener("click", () => {
      if (lastFailedDownload && !state?.download?.active) {
        send("download_url", lastFailedDownload);
      }
    });

    document.getElementById("btn-dl-dismiss").addEventListener("click", () => {
      send("dismiss_download");
    });

    const bindCheck = (id, key) => {
      document.getElementById(id).addEventListener("change", (e) => {
        send("update_settings", { [key]: e.target.checked });
      });
    };
    bindCheck("cfg-pause-fullscreen", "pause_on_fullscreen");
    bindCheck("cfg-pause-maximized", "pause_on_maximized");
    bindCheck("cfg-pause-covered", "pause_on_covered");
    bindCheck("cfg-pause-lock-display", "pause_on_lock_or_display_off");
    bindCheck("cfg-pause-battery", "pause_on_battery");
    bindCheck("cfg-pause-saver", "pause_on_battery_saver");
    bindCheck("cfg-reduce-battery", "reduce_motion_on_battery");
    bindCheck("cfg-aggressive-ram", "aggressive_low_ram");
    bindCheck("cfg-low-mem", "low_memory_guard");
    bindCheck("cfg-hwdec", "hw_decode");
    bindCheck("cfg-automute-fullscreen", "auto_mute_fullscreen");
    bindCheck("cfg-automute-other", "auto_mute_other_audio");
    bindCheck("cfg-global-hotkeys", "global_hotkeys");
    bindCheck("cfg-sync-desktop", "sync_desktop");
    bindCheck("cfg-sync-lockscreen", "sync_lockscreen");
    bindCheck("cfg-restore-quit", "restore_wallpaper_on_quit");
    bindCheck("cfg-autostart", "start_with_windows");
    bindCheck("cfg-start-min", "start_minimized");
    bindCheck("cfg-keyboard-sync", "keyboard_sync");

    document.getElementById("cfg-fps-cap").addEventListener("change", (e) => {
      send("update_settings", { fps_cap: Number(e.target.value) });
    });
    document.getElementById("cfg-sync-seconds").addEventListener("change", (e) => {
      send("update_settings", { sync_frame_seconds: Number(e.target.value) || 0 });
    });

    document.getElementById("btn-reveal-file").addEventListener("click", () => {
      const mon = state?.monitors.find((m) => m.id === selectedMonitorId);
      if (mon?.assignment.wallpaper_id) send("reveal_wallpaper", { id: mon.assignment.wallpaper_id });
    });

    renderQuitControls();

    window.addEventListener("resize", () => {
      if (state) renderInspector();
    });
  }

  function handleMockCommand(cmd, payload) {
    if (!state) {
      state = {
        config: {
          theme: "obsidian",
          accent: "auto",
          layout_mode: "per-monitor",
          pause_on_fullscreen: true,
          pause_on_maximized: true,
          pause_on_covered: false,
          pause_on_lock_or_display_off: true,
          pause_on_battery: true,
          pause_on_battery_saver: true,
          reduce_motion_on_battery: false,
          pause_apps: [],
          aggressive_low_ram: true,
          low_memory_guard: true,
          hw_decode: true,
          fps_cap: 30,
          sync_desktop: true,
          sync_lockscreen: true,
          sync_frame_seconds: 1.5,
          restore_wallpaper_on_quit: false,
          global_muted: true,
          global_paused: false,
          auto_mute_fullscreen: true,
          auto_mute_other_audio: true,
          global_hotkeys: true,
          auto_switch_mode: "off",
          auto_switch_day_id: null,
          auto_switch_night_id: null,
          auto_switch_day_hour: 6,
          auto_switch_night_hour: 18,
          start_with_windows: false,
          start_minimized: false,
          keyboard_sync: false,
        },
        playlists: [],
        auto_muted_other_audio: false,
        auto_muted_fullscreen: false,
        hotkeys_active: true,
        memory_pressure_critical: false,
        auto_switch_slot: "off",
        resolved_accent_hex: "#10893e",
        sync_state: "idle",
        sync_detail: "",
        monitors: [
          {
            id: "\\\\.\\DISPLAY1",
            label: "DISPLAY 1 · PRIMARY",
            left: 0,
            top: 0,
            width: 2560,
            height: 1440,
            is_primary: true,
            assignment: { wallpaper_id: "demo_1", muted: true, volume: 60, paused_manual: false, scale_mode: "cover" },
            state_code: "PLAYING",
            pause_reason: "RUNNING",
            player_ram_mb: 28.4,
          },
          {
            id: "\\\\.\\DISPLAY2",
            label: "DISPLAY 2",
            left: 2560,
            top: 180,
            width: 1920,
            height: 1080,
            is_primary: false,
            assignment: { wallpaper_id: "demo_2", muted: true, volume: 40, paused_manual: false, scale_mode: "cover" },
            state_code: "UNLOADED",
            pause_reason: "PAUSED · MAXIMIZED [Code.exe]",
            player_ram_mb: 0.0,
          },
        ],
        library: [
          {
            id: "demo_1",
            title: "Swiss Night Sky Timelapse (Synthetic Preview)",
            path: "C:\\Users\\Demo\\Videos\\swiss_night_sky.mp4",
            source: "local",
            thumb_path: null,
            frame_path: null,
            size_bytes: 18_400_000,
            width: 3840,
            height: 2160,
          },
          {
            id: "demo_2",
            title: "Concrete Rain Loop (Synthetic Preview)",
            path: "C:\\Users\\Demo\\Videos\\concrete_rain.mp4",
            source: "url",
            thumb_path: null,
            frame_path: null,
            size_bytes: 9_200_000,
            width: 1920,
            height: 1080,
          },
        ],
        power: { on_battery: false, battery_percent: 94, battery_saver: false },
        memory: { daemon_mb: 5.8, players_mb: 28.4, total_backend_mb: 34.2 },
        download: { active: false, title: "", progress_pct: 0, detail: "", error: null },
        tools: {
          mpv_found: true,
          mpv_path: "C:\\Users\\aadhi\\scoop\\apps\\mpv\\current\\mpv.exe",
          ytdlp_found: true,
          ytdlp_path: "C:\\Users\\aadhi\\scoop\\shims\\yt-dlp.exe",
        },
        last_notice: "Preview mode · WALLE active",
        keyboard_available: false,
        keyboard_status: "OFF",
      };
    }

    if (cmd === "update_settings") {
      Object.assign(state.config, payload);
      const map = { auto: "#10893e", cobalt: "#2563eb", emerald: "#059669", violet: "#6d28d9", amber: "#f59e0b", rose: "#be123c" };
      state.resolved_accent_hex = map[state.config.accent] || "#10893e";
      render();
    } else if (cmd === "sync_frames_now") {
      state.sync_state = "synced";
      state.sync_detail = "Desktop & Lock Screen synced";
      render();
    } else if (cmd === "update_monitor") {
      const m = state.monitors.find((x) => x.id === payload.monitor_id);
      if (m) {
        Object.assign(m.assignment, payload);
        if (payload.paused_manual !== undefined) {
          m.state_code = payload.paused_manual ? "UNLOADED" : "PLAYING";
          m.pause_reason = payload.paused_manual ? "PAUSED · MANUAL" : "RUNNING";
          m.player_ram_mb = payload.paused_manual ? 0.0 : 28.4;
        }
        render();
      }
    } else if (cmd === "assign_wallpaper") {
      state.sync_state = "idle";
      for (const m of state.monitors) {
        if (payload.monitor_id === "__ALL__" || m.id === payload.monitor_id) {
          m.assignment.wallpaper_id = payload.wallpaper_id;
          m.state_code = payload.wallpaper_id ? "PLAYING" : "IDLE";
          m.pause_reason = payload.wallpaper_id ? "RUNNING" : "NO WALLPAPER ASSIGNED";
        }
      }
      render();
    } else if (cmd === "dismiss_download") {
      state.download = { active: false, title: "", progress_pct: 0, detail: "", error: null };
      render();
    }
    if (cmd === "get_state") {
      window.__monolithReceive(state);
    }
  }

  bindEvents();
  send("get_state");
})();
