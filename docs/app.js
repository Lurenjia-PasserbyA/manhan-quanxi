/* SPDX-License-Identifier: Apache-2.0 */
/* M4 wasm demo front-end. Pure Canvas 2D + JSON bridge into mhqs-web.wasm. */
(function () {
  "use strict";

  const REGION_COLORS = {
    kitchen: "#6b5a3e",
    pass: "#7a6340",
    dining: "#5c4a33",
    courtyard: "#3f5a43",
    private_room: "#5a3f52",
    viewing: "#3f5060",
    market: "#64443a",
    default: "#4a3d32",
  };
  const KIND_COLORS = {
    stroller: "#7fb7c4",
    guest: "#d8c7a8",
    child: "#e59ab0",
    vendor: "#e0a45c",
    elder: "#a894c9",
  };
  const STATE_GLYPH = {
    wandering: "闲",
    watching: "观",
    seated: "坐",
    toasting: "敬",
    photographing: "拍",
    lion_dance: "狮",
  };
  const SKIN_COLORS = {
    chef_white: "#f4f0e6",
    chef_jade: "#7fbf9a",
    chef_gold: "#e6c66a",
    chef_crimson: "#c96a5a",
  };
  const VIEW_ZOOM = { first_person: 3.2, third_person: 1.9, top_down: 1.0 };
  const VIEW_LABEL = { first_person: "第一人称", third_person: "第三人称", top_down: "俯视全景" };
  const THEME_LABEL = { default: "default·原木", farm_banquet: "farm_banquet·农家宴", night_market: "night_market·夜市", tang_banquet: "tang_banquet·唐宴" };
  const DECOR_GLYPH = {
    snow_lantern: "雪",
    dumpling_steam: "饺",
    plum_branch: "梅",
    red_lantern: "灯",
    chunlian: "联",
    paper_cut: "剪",
    firecrackers: "爆",
    riddle_lantern: "谜",
    tangyuan_steam: "圆",
    moon_lantern: "月",
    mooncake_plate: "饼",
    osmanthus: "桂",
    zongzi_basket: "粽",
    mugwort: "艾",
    congee_pot: "粥",
  };

  const ui = {};
  let exports = null;
  let geometry = null;
  let state = null;
  let viewMode = "top_down";
  let clockMode = "real";
  let clockEpochStart = 0;
  let clockPerfStart = 0;
  let lastFrame = performance.now();
  let lastMoveAt = 0;
  let lastUiUpdate = 0;
  let canvasScale = 1;
  const keys = new Set();
  let toastTimer = null;

  const MOCK_CLOCKS = {
    winter: Date.UTC(2026, 11, 25, 4, 0, 0), // 2026-12-25 12:00 +08:00 (冬至)
    spring: Date.UTC(2027, 1, 10, 4, 0, 0), // 2027-02-10 12:00 +08:00 (春节)
  };

  function $(id) { return document.getElementById(id); }

  function showToast(text, isError) {
    const el = $("event-toast");
    el.textContent = text;
    el.style.borderColor = isError ? "#e07a6a" : "#e3b56b";
    el.style.color = isError ? "#ffd4cb" : "#f0d3a0";
    el.classList.add("show");
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove("show"), 2600);
  }

  function logLine(text) {
    const log = $("log");
    const line = document.createElement("div");
    const now = new Date();
    const stamp = now.toTimeString().slice(0, 8);
    line.textContent = "[" + stamp + "] " + text;
    log.prepend(line);
    while (log.childNodes.length > 20) log.removeChild(log.lastChild);
  }

  function call(command) {
    if (!exports) throw new Error("wasm 未加载");
    const bytes = new TextEncoder().encode(JSON.stringify(command));
    if (bytes.length > exports.mhqs_input_capacity()) {
      throw new Error("命令过长");
    }
    const inPtr = exports.mhqs_input_ptr();
    new Uint8Array(exports.memory.buffer, inPtr, bytes.length).set(bytes);
    const outLen = exports.mhqs_call(bytes.length);
    const outPtr = exports.mhqs_output_ptr();
    const out = new Uint8Array(exports.memory.buffer, outPtr, outLen);
    return JSON.parse(new TextDecoder().decode(out));
  }

  function currentNowMs() {
    if (clockMode === "real") return Date.now();
    return clockEpochStart + Math.floor(performance.now() - clockPerfStart);
  }

  function setClock(mode) {
    clockMode = mode;
    clockEpochStart = mode === "real" ? Date.now() : MOCK_CLOCKS[mode];
    clockPerfStart = performance.now();
    ["clock-real", "clock-winter", "clock-spring"].forEach((id) => {
      $(id).classList.toggle("active", id === "clock-" + mode);
    });
    refreshFestival();
  }

  function refreshFestival() {
    if (!exports) return;
    const res = call({ cmd: "festival", now_ms: currentNowMs() });
    if (res.ok) {
      state = res;
      updateFestivalUI(res.festival);
      updateUI(true);
    }
  }

  function updateFestivalUI(fest) {
    const dot = $("festival-dot");
    const text = $("festival-text");
    const detail = $("festival-detail");
    if (fest && fest.active) {
      dot.style.background = fest.active.theme_color;
      dot.style.boxShadow = "0 0 10px " + fest.active.theme_color;
      text.textContent = fest.active.name + " · 外观生效";
      const upcoming = (fest.upcoming || []).map((f) => f.name).join("、") || "无";
      detail.innerHTML =
        "当前：<b>" + fest.active.name + "</b>（纯外观：主题色 " + fest.active.theme_color +
        "，资产包 " + fest.active.asset_pack + "，UI " + fest.active.ui_theme + "，BGM " + fest.active.bgm_ref +
        "）<br>装饰：" + (fest.active.decorations || []).join("、") + "<br>后续：" + upcoming;
    } else {
      dot.style.background = "#666";
      dot.style.boxShadow = "none";
      text.textContent = "当前无节日 · 仅常规外观";
      const upcoming = (fest && fest.upcoming || []).map((f) => f.name).join("、") || "无";
      detail.innerHTML = "当前无节日外观；服务器时钟决定节日窗口，无数值加成。<br>后续节日：" + upcoming;
    }
  }

  function buildButtons() {
    if (!state) return;
    const themeRow = $("theme-buttons");
    themeRow.innerHTML = "";
    (state.available_themes || []).forEach((theme) => {
      const btn = document.createElement("button");
      btn.textContent = THEME_LABEL[theme] || theme;
      btn.dataset.theme = theme;
      btn.addEventListener("click", () => {
        const res = call({ cmd: "theme", theme });
        if (res.ok) { state = res; toast("地图主题切换为 " + (THEME_LABEL[theme] || theme)); }
        else showToast("主题不可用：" + res.error, true);
        updateUI(true);
      });
      themeRow.appendChild(btn);
    });
    const viewRow = $("view-buttons");
    viewRow.innerHTML = "";
    (state.available_views || []).forEach((view) => {
      const btn = document.createElement("button");
      btn.textContent = VIEW_LABEL[view] || view;
      btn.dataset.view = view;
      btn.addEventListener("click", () => {
        const res = call({ cmd: "view", view });
        if (res.ok) { state = res; viewMode = view; }
        updateUI(true);
      });
      viewRow.appendChild(btn);
    });
    const skinRow = $("skin-buttons");
    skinRow.innerHTML = "";
    ["chef_white", "chef_jade", "chef_gold", "chef_crimson"].forEach((skin) => {
      const btn = document.createElement("button");
      btn.textContent = "衣·" + skin.replace("chef_", "");
      btn.dataset.skin = skin;
      btn.addEventListener("click", () => {
        const res = call({ cmd: "skin", skin });
        if (res.ok) state = res;
        else showToast("皮肤不可用：" + res.error, true);
        updateUI(true);
      });
      skinRow.appendChild(btn);
    });
  }

  function toast(text) { showToast(text, false); }

  function updateUI(force) {
    if (!state) return;
    const now = performance.now();
    if (!force && now - lastUiUpdate < 180) return;
    lastUiUpdate = now;

    $("hud-tick").textContent = String(state.tick || 0);
    const local = (state.players || []).find((p) => p.id === state.local_player_id);
    $("hud-region").textContent = local ? local.region : "-";
    $("hud-theme").textContent = THEME_LABEL[state.theme_id] || state.theme_id;
    $("hud-view").textContent = VIEW_LABEL[viewMode] || viewMode;
    $("hud-players").textContent = String((state.players || []).length);
    $("hud-ambient").textContent = String((state.ambient || []).length);

    document.querySelectorAll("[data-theme]").forEach((b) => b.classList.toggle("active", b.dataset.theme === state.theme_id));
    document.querySelectorAll("[data-view]").forEach((b) => b.classList.toggle("active", b.dataset.view === viewMode));
    if (local) {
      document.querySelectorAll("[data-skin]").forEach((b) => b.classList.toggle("active", local.skin === b.dataset.skin));
    }

    const list = $("collection-list");
    const collection = call({ cmd: "collection" });
    const entries = (collection && collection.entries) || [];
    list.innerHTML = "";
    if (!entries.length) {
      list.innerHTML = '<span class="hint">尚无解锁条目。</span>';
    }
    entries.forEach((entry) => {
      const row = document.createElement("div");
      row.className = "collection-item";
      const tag = document.createElement("span");
      tag.className = "tag";
      tag.textContent = { map: "地图", festival: "节日", skin: "厨衣", recipe: "菜谱" }[entry.collection_type] || entry.collection_type;
      const label = document.createElement("span");
      label.textContent = entry.label + "（" + entry.source_ref + "）";
      row.appendChild(tag);
      row.appendChild(label);
      list.appendChild(row);
    });
  }

  function refreshCollection() {
    updateUI(true);
  }

  function doInteraction() {
    const res = call({ cmd: "interact" });
    if (res.ok) {
      state = res;
      const message = res.event_message || ("交互：" + res.event_kind);
      toast(message);
      logLine(message);
      refreshCollection();
    } else {
      showToast("附近没有可交互目标：" + res.error, true);
    }
    updateUI(true);
  }

  function doBanquet(kind) {
    const command = { cmd: "banquet", kind };
    if (kind === "toast") command.table_id = "main_1";
    else if (geometry && geometry.tables && geometry.tables.length) command.table_id = geometry.tables[0].id;
    const res = call(command);
    if (res.ok) {
      state = res;
      const ev = res.last_event;
      const message = ev ? ev.message : ("氛围事件：" + kind);
      toast(message);
      logLine(message);
      refreshCollection();
    } else {
      showToast("氛围事件被拒绝：" + res.error, true);
    }
    updateUI(true);
  }

  function runScale(ticks) {
    const out = $("scale-result");
    out.textContent = "运行中…";
    setTimeout(() => {
      const t0 = performance.now();
      let res;
      try {
        res = call({ cmd: "simulate_scale", players: 100, ticks });
      } catch (err) {
        out.textContent = "失败：" + err;
        return;
      }
      const ms = performance.now() - t0;
      if (!res.ok) { out.textContent = "失败：" + res.error; return; }
      const perTick = ms / res.ticks;
      out.innerHTML =
        "完成：<b>" + res.players + "</b> 名食客 × <b>" + res.ticks + "</b> ticks（" + res.inputs + " 次输入）<br>" +
        "总耗时 <b>" + ms.toFixed(1) + " ms</b>，平均 <b>" + perTick.toFixed(3) + " ms/tick</b>（30Hz 预算 33ms）<br>" +
        "AOI 可见（玩家 1，半径 4m）：<b>" + res.visible_for_player1 + "</b> 人（上限 150）· 路人 " + res.ambient_npcs + "<br>" +
        "指纹：" + res.fingerprint.slice(0, 24) + "…";
    }, 20);
  }

  /* ---------------- rendering ---------------- */

  function resizeCanvas() {
    const canvas = $("canvas");
    const rect = canvas.getBoundingClientRect();
    const dpr = window.devicePixelRatio || 1;
    const w = Math.max(320, Math.floor(rect.width * dpr));
    const h = Math.max(240, Math.floor(rect.height * dpr));
    if (canvas.width !== w || canvas.height !== h) {
      canvas.width = w;
      canvas.height = h;
    }
    canvasScale = dpr;
  }

  function draw() {
    const canvas = $("canvas");
    const ctx = canvas.getContext("2d");
    const w = canvas.width;
    const h = canvas.height;
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, w, h);
    if (!geometry || !state) {
      ctx.fillStyle = "#120d0a";
      ctx.fillRect(0, 0, w, h);
      return;
    }
    const room = geometry.room;
    const worldW = room.max[0] - room.min[0];
    const worldH = room.max[2] - room.min[2];
    const fit = Math.min(w / worldW, h / worldH) * 0.92;
    const zoom = VIEW_ZOOM[viewMode] || 1;
    const local = (state.players || []).find((p) => p.id === state.local_player_id);
    let centerX = (room.min[0] + room.max[0]) / 2;
    let centerZ = (room.min[2] + room.max[2]) / 2;
    if (viewMode !== "top_down" && local) {
      centerX = local.x;
      centerZ = local.z;
    }
    const s = fit * zoom;
    const toX = (x) => w / 2 + (x - centerX) * s;
    const toY = (z) => h / 2 + (z - centerZ) * s;

    // Background floor.
    ctx.fillStyle = "#16100c";
    ctx.fillRect(0, 0, w, h);
    const x0 = toX(room.min[0]);
    const y0 = toY(room.min[2]);
    const rw = worldW * s;
    const rh = worldH * s;
    ctx.fillStyle = "#241a13";
    ctx.fillRect(x0, y0, rw, rh);

    // Regions.
    (geometry.regions || []).forEach((region) => {
      const rx = toX(region.min[0]);
      const ry = toY(region.min[2]);
      const rrw = (region.max[0] - region.min[0]) * s;
      const rrh = (region.max[2] - region.min[2]) * s;
      ctx.fillStyle = REGION_COLORS[region.kind] || REGION_COLORS.default;
      ctx.globalAlpha = 0.42;
      ctx.fillRect(rx, ry, rrw, rrh);
      ctx.globalAlpha = 1;
      ctx.strokeStyle = "rgba(227,181,107,0.28)";
      ctx.lineWidth = 1 * canvasScale;
      ctx.strokeRect(rx, ry, rrw, rrh);
      if (zoom < 2.4) {
        ctx.fillStyle = "rgba(240,211,160,0.72)";
        ctx.font = Math.max(10, 11 * canvasScale) + "px sans-serif";
        ctx.fillText(region.id, rx + 6 * canvasScale, ry + 14 * canvasScale);
      }
    });

    // Room border.
    ctx.strokeStyle = "#c49a5c";
    ctx.lineWidth = 2 * canvasScale;
    ctx.strokeRect(x0, y0, rw, rh);

    // Props.
    (geometry.props || []).forEach((prop) => {
      const px = toX(prop.x);
      const py = toY(prop.z);
      if (prop.kind === "lantern") {
        ctx.fillStyle = "#e8a04a";
        ctx.beginPath();
        ctx.arc(px, py, 3.6 * canvasScale * Math.min(1.4, zoom), 0, Math.PI * 2);
        ctx.fill();
        ctx.fillStyle = "rgba(232,160,74,0.18)";
        ctx.beginPath();
        ctx.arc(px, py, 9 * canvasScale, 0, Math.PI * 2);
        ctx.fill();
      } else if (prop.kind === "plant") {
        ctx.fillStyle = "#5f8f62";
        ctx.beginPath();
        ctx.arc(px, py, 3 * canvasScale, 0, Math.PI * 2);
        ctx.fill();
      } else if (prop.kind === "shelf") {
        ctx.fillStyle = "#7a5a3a";
        ctx.fillRect(px - 6 * canvasScale, py - 4 * canvasScale, 12 * canvasScale, 8 * canvasScale);
      } else if (prop.kind === "banner") {
        ctx.strokeStyle = "#b8453a";
        ctx.lineWidth = 2.5 * canvasScale;
        ctx.beginPath();
        ctx.moveTo(px, py);
        ctx.lineTo(px, py + 10 * canvasScale);
        ctx.stroke();
      }
    });

    // Tables + seats.
    (geometry.tables || []).forEach((table) => {
      const tx = toX(table.x);
      const ty = toY(table.z);
      ctx.fillStyle = "#3d2b1c";
      ctx.strokeStyle = "#a67c4a";
      ctx.lineWidth = 1.4 * canvasScale;
      ctx.beginPath();
      ctx.arc(tx, ty, 1.2 * s, 0, Math.PI * 2);
      ctx.fill();
      ctx.stroke();
      (table.seats || []).forEach((seat) => {
        ctx.fillStyle = "#6b5237";
        ctx.beginPath();
        ctx.arc(toX(seat.x), toY(seat.z), Math.max(1.6, 0.24 * s), 0, Math.PI * 2);
        ctx.fill();
      });
      if (zoom < 2.2) {
        ctx.fillStyle = "rgba(230,205,165,0.55)";
        ctx.font = Math.max(8, 9 * canvasScale) + "px sans-serif";
        ctx.fillText(table.id.replace("courtyard_", "院").replace("private_", "包").replace("main_", "桌"), tx - 10 * canvasScale, ty + 3 * canvasScale);
      }
    });

    // Stations.
    (geometry.workstations || []).forEach((station) => {
      const st = (state.stations || []).find((item) => item.id === station.id);
      const sx = toX(station.x);
      const sy = toY(station.z);
      ctx.fillStyle = "#4c3a29";
      ctx.strokeStyle = "#d4a86a";
      ctx.lineWidth = 1.5 * canvasScale;
      ctx.fillRect(sx - 10 * canvasScale, sy - 7 * canvasScale, 20 * canvasScale, 14 * canvasScale);
      ctx.strokeRect(sx - 10 * canvasScale, sy - 7 * canvasScale, 20 * canvasScale, 14 * canvasScale);
      if (zoom < 2.8) {
        ctx.fillStyle = "#f0d3a0";
        ctx.font = Math.max(8, 9 * canvasScale) + "px sans-serif";
        const label = { pantry: "食材", prep_table: "案板", stove: "灶", serving_counter: "传菜" }[station.kind] || station.kind;
        ctx.fillText(label, sx - 10 * canvasScale, sy - 10 * canvasScale);
      }
      if (st && st.progress > 0) {
        const ratio = Math.min(1, st.progress / 60);
        ctx.fillStyle = "#e3b56b";
        ctx.fillRect(sx - 9 * canvasScale, sy + 8 * canvasScale, 18 * canvasScale * ratio, 2.5 * canvasScale);
      }
    });

    // Table dishes.
    (state.table_dishes || []).forEach((dish) => {
      const table = (geometry.tables || []).find((t) => t.id === dish.table_id);
      if (!table) return;
      const tx = toX(table.x);
      const ty = toY(table.z);
      ctx.strokeStyle = "#f2c879";
      ctx.lineWidth = 2 * canvasScale;
      ctx.beginPath();
      ctx.arc(tx, ty, 1.45 * s, 0, Math.PI * 2);
      ctx.stroke();
      if (zoom < 2.4) {
        ctx.fillStyle = "#ffe1a8";
        ctx.font = Math.max(9, 10 * canvasScale) + "px sans-serif";
        ctx.fillText(dish.dish_name, tx - 18 * canvasScale, ty - 1.55 * s);
      }
    });

    // Ambient NPCs.
    (state.ambient || []).forEach((npc) => {
      const nx = toX(npc.x);
      const ny = toY(npc.z);
      const color = KIND_COLORS[npc.kind] || "#cfc4b4";
      const isLion = npc.state === "lion_dance";
      const radius = (isLion ? 5.4 : 3.1) * canvasScale * Math.min(1.6, zoom * 0.85);
      ctx.fillStyle = color;
      ctx.globalAlpha = 0.86;
      ctx.beginPath();
      ctx.arc(nx, ny, radius, 0, Math.PI * 2);
      ctx.fill();
      ctx.globalAlpha = 1;
      if (isLion) {
        ctx.strokeStyle = "#ffd36e";
        ctx.lineWidth = 1.6 * canvasScale;
        ctx.beginPath();
        ctx.arc(nx, ny, radius + 3 * canvasScale, 0, Math.PI * 2);
        ctx.stroke();
      }
      if (zoom >= 1.5 || isLion || npc.state !== "wandering") {
        ctx.fillStyle = "#1a1310";
        ctx.font = "bold " + Math.max(8, Math.round(radius * 1.15)) + "px sans-serif";
        ctx.textAlign = "center";
        ctx.textBaseline = "middle";
        ctx.fillText(STATE_GLYPH[npc.state] || "路", nx, ny + 0.5);
        ctx.textAlign = "left";
        ctx.textBaseline = "alphabetic";
      }
    });

    // Players.
    (state.players || []).forEach((player) => {
      const px = toX(player.x);
      const py = toY(player.z);
      const isLocal = player.id === state.local_player_id;
      const radius = (isLocal ? 6.2 : 5.0) * canvasScale;
      ctx.fillStyle = SKIN_COLORS[player.skin] || "#f4f0e6";
      ctx.beginPath();
      ctx.arc(px, py, radius, 0, Math.PI * 2);
      ctx.fill();
      ctx.strokeStyle = isLocal ? "#ffd76a" : "#2a1c14";
      ctx.lineWidth = (isLocal ? 2.4 : 1.2) * canvasScale;
      ctx.stroke();
      // Facing indicator.
      const fx = px - Math.sin(player.yaw) * radius * 1.7;
      const fy = py - Math.cos(player.yaw) * radius * 1.7;
      ctx.strokeStyle = "rgba(255,255,255,0.8)";
      ctx.lineWidth = 1.5 * canvasScale;
      ctx.beginPath();
      ctx.moveTo(px, py);
      ctx.lineTo(fx, fy);
      ctx.stroke();
      if (player.carried_dish) {
        ctx.fillStyle = "#f2c879";
        ctx.beginPath();
        ctx.arc(px + radius, py - radius, 2.8 * canvasScale, 0, Math.PI * 2);
        ctx.fill();
      }
      ctx.fillStyle = isLocal ? "#ffe9bd" : "rgba(235,220,196,0.78)";
      ctx.font = (isLocal ? "bold " : "") + Math.max(9, 10 * canvasScale) + "px sans-serif";
      ctx.textAlign = "center";
      ctx.fillText(isLocal ? "你" : player.name, px, py - radius - 3 * canvasScale);
      ctx.textAlign = "left";
      if (player.carried_dish) {
        ctx.fillStyle = "#ffd98f";
        ctx.font = Math.max(8, 9 * canvasScale) + "px sans-serif";
        ctx.fillText(player.carried_dish, px - 16 * canvasScale, py + radius + 11 * canvasScale);
      }
    });

    // Festival overlay (purely visual).
    const fest = state.festival && state.festival.active;
    if (fest) {
      ctx.save();
      ctx.strokeStyle = fest.theme_color;
      ctx.globalAlpha = 0.85;
      ctx.lineWidth = 5 * canvasScale;
      ctx.strokeRect(3 * canvasScale, 3 * canvasScale, w - 6 * canvasScale, h - 6 * canvasScale);
      ctx.globalAlpha = 0.95;
      ctx.fillStyle = fest.theme_color + "22";
      ctx.fillRect(0, 0, w, 26 * canvasScale);
      // Decorations drift along the top edge.
      const glyphs = (fest.decorations || []).map((d) => DECOR_GLYPH[d] || "·").join(" ");
      ctx.fillStyle = "#fff3dd";
      ctx.font = "bold " + 13 * canvasScale + "px sans-serif";
      ctx.fillText(fest.name + "   " + glyphs, 14 * canvasScale, 18 * canvasScale);
      const t = performance.now() / 1000;
      for (let i = 0; i < 14; i++) {
        const fx = ((i * 97 + t * 14 * (i % 3 + 1)) % (w + 40)) - 20;
        const fy = ((i * 53 + t * 22) % (h + 40)) - 20;
        ctx.globalAlpha = 0.35;
        ctx.fillStyle = fest.theme_color;
        ctx.beginPath();
        ctx.arc(fx, fy, (i % 3 + 1) * 1.4 * canvasScale, 0, Math.PI * 2);
        ctx.fill();
      }
      ctx.restore();
    }

    // Local view cone hint.
    if (viewMode === "first_person" && local) {
      const px = toX(local.x);
      const py = toY(local.z);
      ctx.save();
      ctx.globalAlpha = 0.12;
      ctx.fillStyle = "#ffe6b0";
      ctx.beginPath();
      ctx.moveTo(px, py);
      const yaw = local.yaw;
      const span = Math.PI / 3;
      const len = 120 * canvasScale;
      ctx.arc(px, py, len, -yaw - Math.PI / 2 - span, -yaw - Math.PI / 2 + span);
      ctx.closePath();
      ctx.fill();
      ctx.restore();
    }
  }

  /* ---------------- main loop ---------------- */

  function tickFrame(now) {
    const dt = Math.min(80, now - lastFrame);
    lastFrame = now;

    if (exports) {
      try {
        state = call({ cmd: "advance", ms: dt, now_ms: currentNowMs() });
        if (!state.ok) {
          showToast("状态错误：" + state.error, true);
        }
      } catch (err) {
        console.error(err);
      }

      // Local movement at 30Hz input rate.
      if (keys.size > 0 && now - lastMoveAt >= 33) {
        let dx = 0;
        let dz = 0;
        if (keys.has("w") || keys.has("arrowup")) dz -= 1;
        if (keys.has("s") || keys.has("arrowdown")) dz += 1;
        if (keys.has("a") || keys.has("arrowleft")) dx -= 1;
        if (keys.has("d") || keys.has("arrowright")) dx += 1;
        if (dx !== 0 || dz !== 0) {
          const len = Math.hypot(dx, dz);
          dx /= len; dz /= len;
          const yaw = Math.atan2(-dx, -dz);
          const res = call({ cmd: "move", move_x: 0, move_y: 1, yaw });
          if (res.ok) state = res;
          lastMoveAt = now;
        }
      }
    }
    draw();
    updateUI(false);
    requestAnimationFrame(tickFrame);
  }

  /* ---------------- boot ---------------- */

  async function boot() {
    $("canvas").addEventListener("click", () => $("canvas").focus());
    document.addEventListener("keydown", (event) => {
      const key = event.key.toLowerCase();
      if (["w", "a", "s", "d", "arrowup", "arrowdown", "arrowleft", "arrowright"].includes(key)) {
        keys.add(key);
        event.preventDefault();
      } else if (key === "e" && !event.repeat) {
        doInteraction();
      }
    });
    document.addEventListener("keyup", (event) => keys.delete(event.key.toLowerCase()));
    window.addEventListener("blur", () => keys.clear());
    window.addEventListener("resize", resizeCanvas);

    $("btn-interact").addEventListener("click", doInteraction);
    document.querySelectorAll("[data-banquet]").forEach((btn) => {
      btn.addEventListener("click", () => doBanquet(btn.dataset.banquet));
    });
    $("clock-real").addEventListener("click", () => setClock("real"));
    $("clock-winter").addEventListener("click", () => setClock("winter"));
    $("clock-spring").addEventListener("click", () => setClock("spring"));
    $("scale-run").addEventListener("click", () => runScale(60));
    $("scale-run-300").addEventListener("click", () => runScale(300));

    $("map-banquet").addEventListener("click", () => switchMap("banquet_hall"));
    $("map-kitchen").addEventListener("click", () => switchMap("basic_kitchen"));

    resizeCanvas();
    requestAnimationFrame(tickFrame);

    try {
      const response = await fetch("mhqs_web.wasm", { cache: "no-store" });
      if (!response.ok) throw new Error("HTTP " + response.status);
      const bytes = await response.arrayBuffer();
      const result = await WebAssembly.instantiate(bytes, {});
      exports = result.instance.exports;
      if (!exports.memory || !exports.mhqs_call) throw new Error("wasm 导出缺失");
      const abi = exports.mhqs_abi_version ? exports.mhqs_abi_version() : 0;
      logLine("wasm 加载成功（ABI v" + abi + "，mhqs-web）");
      clockEpochStart = Date.now();
      clockPerfStart = performance.now();
      switchMap("banquet_hall");
    } catch (err) {
      console.error(err);
      showToast("WASM 加载失败：" + err.message, true);
      $("festival-text").textContent = "WASM 加载失败";
      $("scale-result").textContent = "WASM 加载失败：" + err.message;
    }
  }

  function switchMap(map) {
    if (!exports) return;
    const res = call({ cmd: "new", map, bots: map === "basic_kitchen" ? 4 : 14, now_ms: currentNowMs() });
    if (!res.ok) { showToast("场景创建失败：" + res.error, true); return; }
    state = res;
    geometry = res.geometry;
    viewMode = "top_down";
    $("map-banquet").classList.toggle("active", map === "banquet_hall");
    $("map-kitchen").classList.toggle("active", map === "basic_kitchen");
    buildButtons();
    updateFestivalUI(res.festival);
    updateUI(true);
    logLine("切换到场景 " + res.map_id + "（" + res.players.length + " 名食客，路人 " + res.ambient.length + "）");
    toast(map === "banquet_hall" ? "长街宴宴会厅：分区地图 + 路人氛围" : "基础厨房：可走到案台/灶台按 E 交互");
  }

  window.addEventListener("DOMContentLoaded", boot);
})();
