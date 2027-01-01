(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  document.addEventListener("contextmenu", event => event.preventDefault());

  const input = document.getElementById("search-input");
  const shell = document.getElementById("shell");
  const motionBase = document.getElementById("motion-base");
  let pendingCopyHide;
  const pinnedSection = document.getElementById("pinned-section");
  const pinnedGrid = document.getElementById("pinned-grid");
  const calcSection = document.getElementById("calc-section");
  const calcValue = document.getElementById("calc-value");
  const runSection = document.getElementById("run-section");
  const runValue = document.getElementById("run-value");
  const listSection = document.getElementById("list-section");
  const listLabel = document.getElementById("list-label");
  const resultsList = document.getElementById("results-list");
  const emptyState = document.getElementById("empty-state");
  const statusCount = document.getElementById("status-count");
  const powerActions = document.getElementById("power-actions");
  const powerToggle = document.getElementById("power-toggle");
  const profile = document.getElementById("profile");
  const pinFold = document.getElementById("pin-fold");
  const pages = document.getElementById("grid-pages");
  const content = document.getElementById("content");
  let startLayout = false;
  let win7 = false;
  let catalog = false;
  const programs = document.getElementById("programs");
  const places = document.getElementById("places");
  let appGrid = false;
  let launchpad = false;
  let pageSize = 0;
  let currentPage = -1;
  let pageMotion = null;
  let expanded = true;
  let profileLoaded = false;
  const contextMenu = document.getElementById("context-menu");
  const ctxPinBtn = document.getElementById("ctx-pin-btn");

  let flatItems = []; // [{ kind: 'app'|'cmd', data, pinned }]
  let selectedIndex = 0;
  let lastResponse = null;
  let contextTarget = null;
  let searchTimer = null;
  let queryVersion = 0;
  let pinnedCount = 0;
  let pinnedLayout = "grid";
  let savingOrder = false;
  const reorder = pinDrag.attach(pinnedGrid, content, {
    read() {
      if (savingOrder || shell.inert || pageMotion || input.value.trim() || !lastResponse) return;
      const count = Math.min(pinnedCount, lastResponse.pinned.length);
      return { count, paged: launchpad, page: launchpad ? currentPage : 0, size: pageSize || count };
    },
    previewPage(page, from, to) {
      showGridPage(page, pinDrag.move(flatItems, from, to));
    },
    async finish(from, to) {
      const pins = lastResponse.pinned;
      const scroll = content.scrollTop;
      selectedIndex = to;
      lastResponse.pinned = pinDrag.move(pins, from, to);
      render(lastResponse);
      content.scrollTop = scroll;
      focusSearchInput();
      if (from === to) return;
      savingOrder = true;
      ++queryVersion;
      try {
        await invoke("move_pin", { fromId: pins[from].app.id, toId: pins[to].app.id });
      } catch (err) {
        await runQuery();
        delete statusCount.dataset.count;
        statusCount.textContent = "Не удалось изменить порядок: " + err;
      } finally {
        savingOrder = false;
      }
    },
  });

  async function loadTheme() {
    try {
      const css = await invoke("get_active_theme_css");
      document.getElementById("user-theme").textContent = css || "";
      const layout = getComputedStyle(document.documentElement).getPropertyValue("--launcher-layout").trim();
      startLayout = layout === "start";
      win7 = layout === "win7";
      catalog = false;
      document.body.classList.toggle("win7", win7);
      places.hidden = !win7;
      launchpad = layout === "launchpad";
      appGrid = launchpad || layout === "frost";
      document.body.classList.toggle("app-grid", appGrid);
      document.body.classList.toggle("launchpad", launchpad);
      document.body.classList.toggle("frost-panel", layout === "frost");
      input.placeholder = win7 ? "Найти программы и файлы" : launchpad ? "Поиск" : appGrid ? "Приложения" : "Поиск программ…";
      powerToggle.title = appGrid ? "Настройки и питание" : "Питание";
      powerToggle.setAttribute("aria-label", powerToggle.title);
      if ((startLayout || win7) && !profileLoaded) {
        invoke("get_profile_name").then(name => {
          document.getElementById("profile-name").textContent = name;
          profileLoaded = true;
        }).catch(console.error);
      }
      if (lastResponse) render(lastResponse);
    } catch (e) {
      console.error("theme load failed:", e);
    }
  }

  function pinIcon() {
    const icon = document.createElement("span");
    icon.className = "badge-pin";
    icon.title = "Закреплено";
    icon.setAttribute("role", "img");
    icon.setAttribute("aria-label", icon.title);
    icon.innerHTML = '<svg aria-hidden="true" width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="m14 3 7 7m-6-6-5 5-4 1-2 2 8 8 2-2 1-4 5-5M8 16l-5 5"/></svg>';
    return icon;
  }

  function iconElement(app, sizeClass = "") {
    if (app.icon_key) {
      const img = document.createElement("img");
      img.draggable = false;
      img.src = `http://winicon.localhost/${encodeURIComponent(app.icon_key)}`;
      img.alt = "";
      img.loading = launchpad ? "eager" : "lazy";
      if (sizeClass) img.className = sizeClass;
      img.onerror = () => {
        const fb = fallbackIcon(app.name);
        img.replaceWith(fb);
      };
      return img;
    }
    return fallbackIcon(app.name);
  }

  function fallbackIcon(name) {
    const div = document.createElement("div");
    div.className = "fallback-icon";
    div.textContent = (name || "?").trim().charAt(0).toUpperCase();
    return div;
  }

  async function runQuery() {
    const version = ++queryVersion;
    const query = input.value;
    try {
      const res = await invoke("query_launcher", { query, appGrid: appGrid || win7 });
      if (version !== queryVersion || query !== input.value) return;
      lastResponse = res;
      render(res);
    } catch (e) {
      console.error("query failed:", e);
    }
  }

  function appTile(item, idx) {
    const tile = document.createElement("div");
    tile.className = "pin-tile";
    tile.dataset.index = String(idx);
    tile.title = item.app.name;
    const name = document.createElement("div");
    name.className = "pin-name";
    name.textContent = item.app.name;
    tile.append(iconElement(item.app), name);
    tile.addEventListener("pointermove", () => {
      if (selectedIndex !== idx) setSelected(idx, false);
    });
    tile.addEventListener("click", (e) => activateIndex(idx, e.ctrlKey && e.shiftKey));
    tile.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      setSelected(idx, false);
      showContextMenu(e.clientX, e.clientY, { app: item.app, pinned: item.pinned });
    });
    return tile;
  }

  function stopPageMotion() {
    if (!pageMotion) return;
    pageMotion.animation.cancel();
    pageMotion.outgoing.remove();
    pageMotion = null;
  }

  function slidePage(direction) {
    // При быстром развороте продолжаем с текущего положения сетки.
    const transform = pageMotion && getComputedStyle(pinnedSection).transform;
    const offset = transform && transform !== "none" ? new DOMMatrix(transform).m41 : 0;
    stopPageMotion();
    const distance = direction * window.innerWidth;
    const outgoing = pinnedGrid.cloneNode(false);
    outgoing.removeAttribute("id");
    outgoing.classList.add("outgoing-page");
    outgoing.inert = true;
    outgoing.style.transform = `translateX(${-distance}px)`;
    outgoing.append(...pinnedGrid.children);
    pinnedSection.append(outgoing);
    const animation = pinnedSection.animate(
      [{ transform: `translateX(${distance + offset}px)` }, { transform: "translateX(0)" }],
      { duration: 310, easing: "cubic-bezier(.2,.72,.16,1)", fill: "backwards" }
    );
    pageMotion = { animation, outgoing };
    animation.onfinish = () => {
      if (pageMotion?.animation === animation) stopPageMotion();
    };
  }

  function showGridPage(page, preview = null) {
    if (page === currentPage) return;
    if (!preview && launchpad && currentPage >= 0 && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
      slidePage(Math.sign(page - currentPage));
    }
    currentPage = page;
    const first = page * pageSize;
    const tiles = (preview || flatItems).slice(first, first + pageSize).map((item, i) =>
      appTile({ app: item.data, pinned: item.pinned }, first + i));
    pinnedGrid.replaceChildren(...tiles);
    content.scrollTop = 0;
    Array.from(pages.children).forEach((dot, i) => {
      dot.setAttribute("aria-current", i === page ? "page" : "false");
    });
  }

  function changePage(page) {
    if (!pageSize || page < 0 || page * pageSize >= flatItems.length) return;
    hideContextMenu();
    closePowerMenu();
    setSelected(page * pageSize, false);
    focusSearchInput();
  }

  function renderGrid(res) {
    const ids = new Set(res.pinned.map(item => item.app.id));
    const items = [...res.pinned, ...res.apps.filter(item => !ids.has(item.app.id))];
    if (!items.length) {
      listSection.classList.remove("hidden");
      listLabel.textContent = "";
      emptyState.textContent = !input.value && res.display_mode === "pinned"
        ? "Нет закреплённых приложений. Начните вводить для поиска." : "Ничего не найдено";
      emptyState.classList.remove("hidden");
      return;
    }
    pinnedLayout = "grid";
    if (launchpad) {
      const scale = Math.max(50, Math.min(120, res.launchpad_scale ?? 75));
      pinnedSection.style.setProperty("--launchpad-scale", scale / 100);
    }
    pinnedGrid.classList.remove("pinned-list");
    pinnedSection.classList.remove("hidden");
    flatItems = items.map(({ app, pinned }) => ({ kind: "app", data: app, pinned: pinned || ids.has(app.id) }));
    pinnedCount = items.length;
    const root = getComputedStyle(document.documentElement);
    pageSize = launchpad
      ? (parseInt(root.getPropertyValue("--columns"), 10) || 7) * (parseInt(root.getPropertyValue("--rows"), 10) || 5)
      : items.length;
    const count = Math.ceil(items.length / pageSize);
    if (launchpad && count > 1) {
      pages.classList.remove("hidden");
      for (let i = 0; i < count; i++) {
        const dot = document.createElement("button");
        dot.type = "button";
        dot.setAttribute("aria-label", `Страница ${i + 1} из ${count}`);
        dot.addEventListener("click", () => changePage(i));
        pages.append(dot);
      }
    }
    setSelected(Math.min(selectedIndex, items.length - 1), false);
  }

  function render(res) {
    reorder.cancel(false);
    stopPageMotion();
    hideContextMenu();
    closePowerMenu();
    flatItems = [];
    pinnedCount = 0;
    pageSize = 0;
    currentPage = -1;
    pages.replaceChildren();
    pages.classList.add("hidden");
    programs.hidden = !win7 || !!input.value.trim() || res.display_mode === "pinned";
    if (!programs.hidden) {
      programs.textContent = catalog ? "Назад" : "Все программы";
      programs.classList.toggle("back", catalog);
      const apps = catalog
        ? [...res.apps].sort((a, b) => a.app.name.localeCompare(b.app.name, "ru", { numeric: true }))
        : res.apps.filter(item => !item.pinned).slice(0, Math.max(0, 10 - res.pinned.length));
      res = { ...res, apps, pinned: catalog ? [] : res.pinned };
    }
    pinnedLayout = win7 ? "list" : res.pinned_layout || "grid";
    pinnedGrid.innerHTML = "";
    pinnedGrid.classList.toggle("pinned-list", pinnedLayout === "list");
    resultsList.innerHTML = "";

    statusCount.textContent = `${res.total_apps} программ`;
    statusCount.dataset.count = "";
    powerActions.classList.toggle("hidden", !appGrid && !res.show_power_buttons);
    powerActions.classList.toggle("without-power", !res.show_power_buttons);
    document.body.dataset.backdrop = document.body.classList.contains("frost-panel")
      ? "none" : res.backdrop || "none";

    pinnedSection.classList.add("hidden");
    calcSection.classList.add("hidden");
    runSection.classList.add("hidden");
    listSection.classList.add("hidden");
    emptyState.classList.add("hidden");

    if (res.mode === "calc") {
      calcSection.classList.remove("hidden");
      calcValue.textContent = res.calc_result ?? "Введите выражение, напр. 12*45";
      return;
    }

    if (res.mode === "run") {
      runSection.classList.remove("hidden");
      runValue.textContent = res.run_text || "cmd / путь / URL";
      return;
    }

    if (res.mode === "cmd") {
      listSection.classList.remove("hidden");
      listLabel.textContent = "Системные команды";
      if (!res.commands.length) {
        emptyState.classList.remove("hidden");
        return;
      }
      res.commands.forEach((cmd, idx) => {
        flatItems.push({ kind: "cmd", data: cmd, pinned: false });
        const li = document.createElement("li");
        li.className = "result-row";
        li.dataset.index = String(idx);

        const icon = fallbackIcon(">");
        const text = document.createElement("div");
        text.className = "row-text";
        const title = document.createElement("div");
        title.className = "row-title";
        title.textContent = cmd.title;
        const sub = document.createElement("div");
        sub.className = "row-sub";
        sub.textContent = cmd.subtitle;
        text.append(title, sub);

        li.append(icon, text);
        li.addEventListener("mouseenter", () => setSelected(idx, false));
        li.addEventListener("click", () => activateIndex(idx, false));
        resultsList.appendChild(li);
      });
      setSelected(0, false);
      return;
    }

    // Режим приложений ("apps")
    if (appGrid) return renderGrid(res);
    if (res.pinned.length > 0) {
      pinnedSection.classList.remove("hidden");
      const cols = parseInt(getComputedStyle(document.documentElement).getPropertyValue("--start-cols"), 10) || 6;
      const foldable = startLayout && pinnedLayout === "grid" && res.pinned.length > cols * 2;
      pinFold.classList.toggle("hidden", !foldable);
      pinFold.setAttribute("aria-expanded", String(expanded));
      pinFold.querySelector("span").textContent = expanded ? "Свернуть" : "Развернуть";
      const visiblePins = foldable && !expanded ? res.pinned.slice(0, cols * 2) : res.pinned;
      pinnedCount = visiblePins.length;
      visiblePins.forEach((item) => {
        const idx = flatItems.length;
        flatItems.push({ kind: "app", data: item.app, pinned: true });
        if (pinnedLayout === "list") {
          const row = document.createElement("div");
          row.className = "result-row";
          row.dataset.index = String(idx);

          const text = document.createElement("div");
          text.className = "row-text";
          const title = document.createElement("div");
          title.className = "row-title";
          title.textContent = item.app.name;
          text.appendChild(title);

          const badges = document.createElement("div");
          badges.className = "row-badges";
          if (res.show_pin_icon && res.display_mode !== "pinned") {
            badges.appendChild(pinIcon());
          }
          if (res.show_uwp_badge && item.app.kind === "uwp") {
            const b = document.createElement("span");
            b.className = "badge";
            b.textContent = "UWP";
            badges.appendChild(b);
          }

          row.append(iconElement(item.app), text, badges);
          row.addEventListener("mouseenter", () => setSelected(idx, false));
          row.addEventListener("click", (e) => activateIndex(idx, e.ctrlKey && e.shiftKey));
          row.addEventListener("contextmenu", (e) => {
            e.preventDefault();
            setSelected(idx, false);
            showContextMenu(e.clientX, e.clientY, { app: item.app, pinned: true });
          });
          pinnedGrid.appendChild(row);
        } else {
          pinnedGrid.appendChild(appTile({ app: item.app, pinned: true }, idx));
        }
      });
    }

    const pinnedOnlyEmptyQuery = !input.value.trim() && res.display_mode === "pinned";
    if (pinnedOnlyEmptyQuery) {
      if (res.pinned.length === 0) {
        listSection.classList.remove("hidden");
        listLabel.textContent = "Закреплённые";
        emptyState.textContent = "Нет закреплённых приложений (начните вводить для поиска)";
        emptyState.classList.remove("hidden");
      } else {
        const defaultIdx = Math.min(selectedIndex, Math.max(flatItems.length - 1, 0));
        setSelected(defaultIdx, false);
      }
      return;
    }

    emptyState.textContent = "Ничего не найдено";
    listSection.classList.remove("hidden");
    listLabel.textContent = input.value.trim() ? "Результаты поиска" : "Все программы";

    if (res.apps.length === 0 && res.pinned.length === 0) {
      emptyState.classList.remove("hidden");
      return;
    }

    res.apps.forEach((item) => {
      const idx = flatItems.length;
      flatItems.push({ kind: "app", data: item.app, pinned: item.pinned });

      const li = document.createElement("li");
      li.className = "result-row";
      li.dataset.index = String(idx);

      const text = document.createElement("div");
      text.className = "row-text";
      const title = document.createElement("div");
      title.className = "row-title";
      title.textContent = item.app.name;
      text.appendChild(title);

      const badges = document.createElement("div");
      badges.className = "row-badges";
      if (res.show_pin_icon && item.pinned) {
        badges.appendChild(pinIcon());
      }
      if (res.show_uwp_badge && item.app.kind === "uwp") {
        const b = document.createElement("span");
        b.className = "badge";
        b.textContent = "UWP";
        badges.appendChild(b);
      }

      li.append(iconElement(item.app), text, badges);
      li.addEventListener("mouseenter", () => setSelected(idx, false));
      li.addEventListener("click", (e) => activateIndex(idx, e.ctrlKey && e.shiftKey));
      li.addEventListener("contextmenu", (e) => {
        e.preventDefault();
        setSelected(idx, false);
        showContextMenu(e.clientX, e.clientY, { app: item.app, pinned: item.pinned });
      });
      resultsList.appendChild(li);
    });

    const defaultIdx = Math.min(selectedIndex, Math.max(flatItems.length - 1, 0));
    setSelected(input.value.trim() ? 0 : defaultIdx, false);
  }

  function setSelected(idx, scroll = true) {
    if (scroll && (startLayout || appGrid)) document.body.classList.add("keyboard-selection");
    if (!flatItems.length) return;
    selectedIndex = ((idx % flatItems.length) + flatItems.length) % flatItems.length;
    if (pageSize) showGridPage(Math.floor(selectedIndex / pageSize));
    document.querySelectorAll(".selected").forEach((el) => el.classList.remove("selected"));
    const el = document.querySelector(`[data-index="${selectedIndex}"]`);
    if (el) {
      el.classList.add("selected");
      if (scroll && !(launchpad && pageSize)) {
        el.scrollIntoView({ block: "nearest" });
      }
    }
  }

  async function activateIndex(idx, asAdmin) {
    const item = flatItems[idx];
    if (!item) return;
    if (item.kind === "app") {
      await invoke("launch_app", { id: item.data.id, asAdmin });
    } else if (item.kind === "cmd") {
      await invoke("run_system_action", { action: item.data.action });
    }
  }

  function resetInput() {
    input.value = "";
    selectedIndex = 0;
  }

  function showContextMenu(x, y, target) {
    closePowerMenu();
    contextTarget = target;
    ctxPinBtn.textContent = target.pinned ? "Открепить" : "Закрепить";
    contextMenu.classList.remove("hidden");

    const rect = contextMenu.getBoundingClientRect();
    const clampedX = Math.min(x, window.innerWidth - rect.width - 8);
    const clampedY = Math.min(y, window.innerHeight - rect.height - 8);
    contextMenu.style.left = `${Math.max(6, clampedX)}px`;
    contextMenu.style.top = `${Math.max(6, clampedY)}px`;
  }

  function hideContextMenu() {
    contextMenu.classList.add("hidden");
    contextTarget = null;
  }

  contextMenu.addEventListener("click", async (e) => {
    const btn = e.target.closest("button");
    if (!btn || !contextTarget) return;
    const action = btn.dataset.action;
    const { app } = contextTarget;
    hideContextMenu();

    try {
      if (action === "open") {
        await invoke("launch_app", { id: app.id, asAdmin: false });
      } else if (action === "admin") {
        await invoke("launch_app", { id: app.id, asAdmin: true });
      } else if (action === "pin") {
        await invoke("toggle_pin", { id: app.id });
        await runQuery();
      } else if (action === "location") {
        await invoke("open_app_location", { id: app.id });
      } else if (action === "copy") {
        await navigator.clipboard.writeText(app.target || app.aumid);
      }
    } catch (err) {
      delete statusCount.dataset.count;
      statusCount.textContent = String(err);
    }
  });

  function closePowerMenu() {
    powerToggle.setAttribute("aria-expanded", "false");
  }

  powerToggle.addEventListener("click", () => {
    const open = powerToggle.getAttribute("aria-expanded") !== "true";
    powerToggle.setAttribute("aria-expanded", String(open));
    if (open) hideContextMenu();
  });
  profile.addEventListener("click", () => invoke("run_system_action", { action: "settings" }));
  places.addEventListener("click", e => {
    const action = e.target.closest("button")?.dataset.place;
    if (action) invoke("run_system_action", { action }).catch(console.error);
  });
  programs.addEventListener("click", () => {
    catalog = !catalog;
    selectedIndex = content.scrollTop = 0;
    render(lastResponse);
    focusSearchInput();
  });
  document.getElementById("grid-settings").addEventListener("click", () => {
    closePowerMenu();
    invoke("run_system_action", { action: "settings" });
  });
  let lastWheel = -Infinity;
  shell.addEventListener("wheel", (e) => {
    if (reorder.moving()) { e.preventDefault(); return; }
    if (!launchpad || !pages.childElementCount || !contextMenu.classList.contains("hidden")) return;
    const delta = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
    if (Math.abs(delta) < 3 || e.timeStamp - lastWheel < 240) return;
    lastWheel = e.timeStamp;
    changePage(currentPage + Math.sign(delta));
  });
  shell.addEventListener("click", (e) => {
    if (launchpad && !pageMotion && !e.target.closest(".pin-tile, .result-row, .calc-card, .run-card, .search-bar, .footer, #grid-pages")
        && contextMenu.classList.contains("hidden") && powerToggle.getAttribute("aria-expanded") !== "true") {
      invoke("hide_launcher_window");
    }
  });
  pinFold.addEventListener("click", () => {
    expanded = !expanded;
    selectedIndex = 0;
    render(lastResponse);
    focusSearchInput();
  });
  window.addEventListener("resize", () => {
    if (lastResponse && (appGrid || (startLayout && lastResponse.pinned.length))) render(lastResponse);
  });
  document.addEventListener("pointermove", () => {
    if (startLayout || appGrid) document.body.classList.remove("keyboard-selection");
  });

  powerActions.addEventListener("click", async (e) => {
    const btn = e.target.closest("button[data-power]");
    if (!btn) return;
    e.stopPropagation();
    closePowerMenu();
    const action = btn.dataset.power;
    try {
      await invoke("run_system_action", { action });
    } catch (err) {
      delete statusCount.dataset.count;
      statusCount.textContent = String(err);
    }
  });

  document.addEventListener("click", (e) => {
    if (!powerActions.contains(e.target)) closePowerMenu();
    if (!contextMenu.contains(e.target)) {
      hideContextMenu();
    }
  });

  input.addEventListener("input", () => {
    selectedIndex = 0;
    content.scrollTop = 0;
    clearTimeout(searchTimer);
    searchTimer = setTimeout(runQuery, 20);
  });

  function getPinnedGridCols() {
    if (launchpad) return parseInt(getComputedStyle(document.documentElement).getPropertyValue("--columns"), 10) || 7;
    const tiles = pinnedGrid.children;
    if (!tiles.length) return 1;
    const firstTop = tiles[0].getBoundingClientRect().top;
    let cols = 1;
    for (let i = 1; i < tiles.length; i++) {
      if (Math.abs(tiles[i].getBoundingClientRect().top - firstTop) < 4) {
        cols++;
      } else {
        break;
      }
    }
    return cols;
  }

  document.addEventListener("keydown", async (e) => {
    if (shell.inert) return;
    if (reorder.moving()) {
      e.preventDefault();
      if (e.key === "Escape") reorder.cancel();
      return;
    }
    if (powerToggle.getAttribute("aria-expanded") === "true") {
      if (e.key === "Escape") {
        e.preventDefault();
        closePowerMenu();
        focusSearchInput();
      } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const options = Array.from(powerActions.querySelectorAll("#power-menu button")).filter(btn => btn.getClientRects().length);
        const pos = options.indexOf(document.activeElement);
        const next = e.key === "ArrowDown" ? pos + 1 : (pos < 0 ? options.length - 1 : pos - 1);
        options[(next + options.length) % options.length].focus();
      }
      return;
    }
    if (e.target.closest?.("button") && ["Enter", " "].includes(e.key)) return;
    if (e.key === "Escape") {
      e.preventDefault();
      if (!contextMenu.classList.contains("hidden")) {
        hideContextMenu();
      } else if (input.value) {
        input.value = "";
        selectedIndex = 0;
        runQuery();
      } else if (win7 && catalog) {
        programs.click();
      } else {
        await invoke("hide_launcher_window");
      }
      return;
    }

    const inPinnedGrid = pinnedLayout === "grid" && pinnedCount > 0;
    if (launchpad && pageSize && (e.key === "PageDown" || e.key === "PageUp")) {
      e.preventDefault();
      changePage(currentPage + (e.key === "PageDown" ? 1 : -1));
      return;
    }
    const emptyQuery = !input.value;

    if (e.key === "ArrowRight" && inPinnedGrid && emptyQuery && selectedIndex < pinnedCount) {
      e.preventDefault();
      setSelected((selectedIndex + 1) % pinnedCount, true);
      return;
    }
    if (e.key === "ArrowLeft" && inPinnedGrid && emptyQuery && selectedIndex < pinnedCount) {
      e.preventDefault();
      setSelected((selectedIndex - 1 + pinnedCount) % pinnedCount, true);
      return;
    }

    if (e.key === "ArrowDown" || (e.ctrlKey && e.key.toLowerCase() === "j")) {
      e.preventDefault();
      if (inPinnedGrid && selectedIndex < pinnedCount) {
        const cols = getPinnedGridCols();
        const next = selectedIndex + cols;
        if (next < pinnedCount) {
          setSelected(next, true);
        } else if (pinnedCount < flatItems.length) {
          setSelected(pinnedCount, true);
        } else {
          setSelected(selectedIndex % cols, true);
        }
      } else {
        setSelected(selectedIndex + 1, true);
      }
      return;
    }
    if (e.key === "ArrowUp" || (e.ctrlKey && e.key.toLowerCase() === "k")) {
      e.preventDefault();
      if (inPinnedGrid && selectedIndex < pinnedCount) {
        const cols = getPinnedGridCols();
        const prev = selectedIndex - cols;
        if (prev >= 0) {
          setSelected(prev, true);
        } else if (pinnedCount < flatItems.length) {
          setSelected(flatItems.length - 1, true);
        } else {
          const col = selectedIndex % cols;
          const lastRowStart = Math.floor((pinnedCount - 1) / cols) * cols;
          setSelected(Math.min(pinnedCount - 1, lastRowStart + col), true);
        }
      } else {
        setSelected(selectedIndex - 1, true);
      }
      return;
    }
    if (e.key === "Tab") {
      e.preventDefault();
      setSelected(selectedIndex + (e.shiftKey ? -1 : 1), true);
      return;
    }
    if (e.key === "Home") {
      e.preventDefault();
      setSelected(0, true);
      return;
    }
    if (e.key === "End") {
      e.preventDefault();
      setSelected(flatItems.length - 1, true);
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      if (lastResponse?.mode === "calc" && lastResponse.calc_result) {
        await navigator.clipboard.writeText(lastResponse.calc_result);
        delete statusCount.dataset.count;
        statusCount.textContent = `Скопировано: ${lastResponse.calc_result}`;
        pendingCopyHide = setTimeout(() => invoke("hide_launcher_window"), 180);
        return;
      }
      if (lastResponse?.mode === "run" && lastResponse.run_text) {
        await invoke("run_shell_command", { command: lastResponse.run_text });
        return;
      }
      await activateIndex(selectedIndex, e.ctrlKey && e.shiftKey);
      return;
    }

    if (
      document.activeElement !== input &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey &&
      (e.key.length === 1 || e.key === "Backspace")
    ) {
      input.focus({ preventScroll: true });
    }
  });

  function focusSearchInput() {
    if (!shell.inert && contextMenu.classList.contains("hidden") &&
        powerToggle.getAttribute("aria-expanded") !== "true") {
      input.focus({ preventScroll: true });
    }
  }

  window.addEventListener("focus", focusSearchInput);
  listen("launcher-focus", focusSearchInput);

  let closingToken = null;
  listen("launcher-closing", async ({ payload: [effect, duration, token] }) => {
    closingToken = token;
    reorder.cancel();
    clearTimeout(pendingCopyHide);
    stopPageMotion();
    hideContextMenu();
    closePowerMenu();
    shell.inert = true;
    await launcherMotion.play(shell, effect, duration, false, true, motionBase);
    if (duration && closingToken === token) await invoke("finish_launcher_hide", { token });
  });

  function prepareSearch() {
    catalog = false;
    closingToken = null;
    clearTimeout(searchTimer);
    ++queryVersion;
    resetInput();
    shell.inert = false;
    focusSearchInput();
  }

  // Готовим пустое поле, пока окно скрыто. При следующем показе пользователь
  // уже может печатать до прихода события launcher-opened.
  listen("launcher-hidden", ({ payload: token }) => {
    if (token === closingToken) prepareSearch();
  });

  listen("launcher-opened", ({ payload: [effect, duration, token] }) => {
    clearTimeout(pendingCopyHide);
    if (closingToken !== null) prepareSearch(); // Прервана анимация закрытия.
    document.body.classList.remove("keyboard-selection");
    content.scrollTop = 0;
    focusSearchInput();
    if (!document.hasFocus()) invoke("launcher_input_ready", { token });
    launcherMotion.play(shell, effect, duration, true, false, motionBase);
    runQuery();
  }).then(() => {
    // Окно могли открыть до регистрации обработчиков при холодном старте.
    focusSearchInput();
    return invoke("launcher_input_ready", { token: null });
  });

  listen("apps-reloaded", () => {
    runQuery();
  });

  listen("theme-changed", () => {
    loadTheme().then(runQuery);
  });

  loadTheme().then(runQuery);
})();
