(() => {
  const { invoke } = window.__TAURI__.core;
  document.addEventListener("contextmenu", event => event.preventDefault());

  const nav = document.getElementById("sidebar-nav");
  const main = document.querySelector(".main-scroll");
  const saveButton = document.getElementById("btn-save");
  const discardButton = document.getElementById("btn-discard");
  const autosave = document.getElementById("opt-autosave");
  const animations = document.getElementById("opt-settings-animations");
  let autosaveTimer;
  let revision = 0;
  let saving = false;
  const moduleViews = new Map();
  const themes = new Map();
  const globalPreview = document.getElementById("global-preview");
  let statusTimer;
  const searchInput = document.getElementById("settings-search");
  const saveStatus = document.getElementById("save-status");
  let dirty = false;
  const checkUpdates = document.getElementById("opt-check-updates");
  const autoUpdate = document.getElementById("opt-auto-update");
  const updateAction = document.getElementById("update-action");
  const updateStatus = document.getElementById("update-status");
  const version = document.getElementById("app-version");
  let release = null;
  let historyText = "";

  function syncUpdateOptions() {
    autoUpdate.disabled = !checkUpdates.checked;
    if (autoUpdate.disabled) autoUpdate.checked = false;
  }
  checkUpdates.addEventListener("change", syncUpdateOptions);
  version.addEventListener("click", () => {
    navigate("general");
    document.getElementById("updates").scrollIntoView({ block: "nearest" });
    updateAction.focus();
  });
  document.getElementById("show-changelog").addEventListener("click", () => {
    const notes = document.getElementById("release-notes");
    notes.replaceChildren();
    const upcoming = release ? "## " + release.version + " · Доступно обновление\n" + release.notes + "\n" : "";
    let list;
    for (const line of (upcoming + historyText).split(/\r?\n/)) {
      if (line.startsWith("## ")) {
        list = element("ul");
        notes.append(element("h3", "", line.slice(3)), list);
      } else if (line.trim() && !line.startsWith("# ") && list) {
        list.append(element("li", "", line.replace(/^- /, "")));
      }
    }
    document.getElementById("changelog").showModal();
  });

  async function runUpdate(startup = false) {
    if (updateAction.disabled) return;
    updateAction.disabled = true;
    try {
      if (!release) {
        updateStatus.textContent = "Проверка на GitHub…";
        release = await invoke("check_update");
        if (!release) {
          updateStatus.textContent = "Установлена последняя версия";
          return;
        }
        version.classList.add("available");
        version.title = "Доступна версия " + release.version;
        updateAction.textContent = "Установить и перезапустить";
        updateAction.className = "btn-primary";
        updateStatus.textContent = "Доступна версия " + release.version;
        if (!startup || !autoUpdate.checked || dirty) return;
      }
      if (dirty || saving || !currentConfig) {
        updateStatus.textContent = "Сначала сохраните настройки";
        return;
      }
      main.inert = true;
      syncSaveControls();
      updateStatus.textContent = "Загрузка и проверка подписи…";
      await invoke("install_update", { version: release.version });
    } catch (error) {
      release = null;
      version.classList.remove("available");
      version.title = "Открыть настройки обновлений";
      updateStatus.textContent = String(error);
      updateAction.textContent = "Проверить ещё раз";
      updateAction.className = "btn-secondary";
    } finally {
      if (main.inert) {
        main.inert = false;
        syncSaveControls();
      }
      updateAction.disabled = false;
    }
  }
  updateAction.addEventListener("click", () => runUpdate());


  const el = {
    autostart: document.getElementById("opt-autostart"),
    hideUninstallers: document.getElementById("opt-hide-uninstallers"),
    uwpBadge: document.getElementById("opt-uwp-badge"),
    pinIcon: document.getElementById("opt-pin-icon"),
    powerButtons: document.getElementById("opt-power-buttons"),
    displayMode: document.getElementById("opt-display-mode"),
    pinnedLayout: document.getElementById("opt-pinned-layout"),
    maxResults: document.getElementById("opt-max-results"),
    hotkey: document.getElementById("opt-hotkey"),
    winHook: document.getElementById("opt-win-hook"),
    startBtnHook: document.getElementById("opt-start-btn-hook"),
    hideFullscreen: document.getElementById("opt-hide-fullscreen"),
    blacklist: document.getElementById("opt-blacklist"),
    position: document.getElementById("opt-position"),
    monitor: document.getElementById("opt-monitor"),
    theme: document.getElementById("opt-theme"),
    backdrop: document.getElementById("opt-backdrop"),
    shadow: document.getElementById("opt-shadow"),
    launchpadScale: document.getElementById("opt-launchpad-scale"),
    enter: document.getElementById("opt-enter"),
    exit: document.getElementById("opt-exit"),
    enterDuration: document.getElementById("opt-enter-duration"),
    exitDuration: document.getElementById("opt-exit-duration"),
    width: document.getElementById("opt-width"),
    height: document.getElementById("opt-height"),
    offsetY: document.getElementById("opt-offset-y"),
    modulesList: document.getElementById("modules-list"),
    pathsInfo: document.getElementById("info-paths"),
  };

  const SLIDER_DEFAULTS = {
    launchpadScale: { input: el.launchpadScale, label: document.getElementById("val-launchpad-scale"), suffix: "%" },
    shadow: { input: el.shadow, label: document.getElementById("val-shadow"), suffix: "%" },
    enterDuration: { input: el.enterDuration, label: document.getElementById("val-enter-duration"), suffix: " мс" },
    exitDuration: { input: el.exitDuration, label: document.getElementById("val-exit-duration"), suffix: " мс" },
    maxResults: { input: el.maxResults, label: document.getElementById("val-max-results"), def: 60, suffix: "" },
    width: { input: el.width, label: document.getElementById("val-width"), def: 660, suffix: " px" },
    height: { input: el.height, label: document.getElementById("val-height"), def: 540, suffix: " px" },
    offsetY: { input: el.offsetY, label: document.getElementById("val-offset-y"), def: 0, suffix: " px" },
  };

  let currentConfig = null;
  const inputMode = document.getElementById("opt-input-mode");
  const startOptions = document.getElementById("start-options");
  const inputState = document.getElementById("input-state");
  const inputSummary = document.getElementById("input-summary");
  const inputDetail = document.getElementById("input-detail");
  const restartInput = document.getElementById("restart-input");
  const recorder = shortcutRecorder.attach(el.hotkey, invoke, window.__TAURI__.event.listen, markDirty);
  let restarting = false;
  let polling = false;
  let restartError = "";

  function syncInputMode() {
    startOptions.hidden = inputMode.value !== "start";
    if (!startOptions.hidden && !el.winHook.checked && !el.startBtnHook.checked) {
      el.winHook.checked = el.startBtnHook.checked = true;
    }
  }

  inputMode.addEventListener("input", syncInputMode);
  startOptions.addEventListener("input", () => {
    if (!el.winHook.checked && !el.startBtnHook.checked) {
      inputMode.value = "shortcut";
      syncInputMode();
    }
  });

  function showInputHealth(level, text, summary, detail = "") {
    if (inputState.textContent !== text) inputState.textContent = text;
    inputState.dataset.level = level;
    inputSummary.textContent = summary;
    inputDetail.textContent = detail;
    inputDetail.hidden = !detail;
  }

  function renderInputHealth(s) {
    const combo = currentConfig.hotkey.combo;
    const issues = [];
    if (restartError) issues.push(restartError);
    if (s.shortcut === "conflict") issues.push("Комбинация " + combo + " уже занята. Выберите другую.");
    if (s.shortcut === "invalid") issues.push("Проверьте сочетание клавиш. Например, Alt+Space.");
    if (s.shortcut === "error") issues.push("Windows не зарегистрировала сочетание. Попробуйте другое.");
    if (s.worker === "stopped" || s.worker === "timeout") issues.push("Обработчик «Пуска» не отвечает. Перезапустите его.");
    if (s.worker === "running") {
      if (s.win_key && !s.keyboard_registered) issues.push("Не удалось включить обработку Win.");
      if (s.start_button && !s.mouse_registered) issues.push("Не удалось включить обработку кликов.");
      else if (s.start_button && !s.buttons) issues.push("Кнопка «Пуск» пока не найдена на панели задач.");
      if (s.menu_errors) issues.push("Не все системные сочетания удалось обработать.");
    }
    const parts = [];
    if (s.shortcut === "registered") parts.push(combo);
    if (s.win_key) parts.push("Нажатий Win — " + s.taps);
    if (s.start_button) parts.push("Кликов по «Пуску» — " + s.clicks);
    if (s.ignored_win) parts.push("Программных Win — " + s.ignored_win);
    if (s.passed_win) parts.push("Передано Windows — " + s.passed_win);
    let text = s.worker === "off" ? "Стандартный режим" : "Обработчик запущен";
    let level = "ready";
    if (s.worker === "starting") { text = "Запуск обработчика…"; level = ""; }
    if (s.blocked) { text = "Пауза по правилу исключения"; level = ""; }
    if (issues.length) { text = "Требуется проверка"; level = "error"; }
    const pending = el.hotkey.value.trim() !== combo ||
      (inputMode.value === "start" && el.winHook.checked) !== s.win_key ||
      (inputMode.value === "start" && el.startBtnHook.checked) !== s.start_button;
    restartInput.disabled = pending;
    if (pending) issues.push("Показано текущее состояние. Сохраните изменения для проверки.");
    showInputHealth(level, text, parts.join("  ·  "), issues.join(" "));
  }

  async function refreshInput() {
    if (!currentConfig || restarting || polling || document.hidden || !inputState.closest(".tab.active")) return;
    polling = true;
    try {
      const status = await invoke("input_status");
      if (!restarting) renderInputHealth(status);
    } catch (err) {
      showInputHealth("error", "Диагностика недоступна", String(err));
    } finally { polling = false; }
  }

  restartInput.addEventListener("click", async () => {
    restarting = restartInput.disabled = true;
    restartError = "";
    showInputHealth("", "Перезапуск…", "Проверяем горячую клавишу и обработчик «Пуска».");
    try {
      await invoke("restart_input");
    } catch (err) {
      restartError = "Не удалось перезапустить обработчик. " + err;
    } finally {
      restarting = restartInput.disabled = false;
      refreshInput();
    }
  });
  setInterval(refreshInput, 1000);
  document.addEventListener("visibilitychange", refreshInput);

  function activateTab(tabId) {
    if (tabId !== "module-bar") finishBarEdit();
    nav.querySelectorAll(".nav-btn").forEach((btn) => {
      const active = btn.dataset.tab === tabId;
      btn.classList.toggle("active", active);
      if (active) btn.setAttribute("aria-current", "page");
      else btn.removeAttribute("aria-current");
    });
    main.querySelectorAll(".tab").forEach((tab) => tab.classList.toggle("active", tab.id === "tab-" + tabId));
    main.scrollTop = 0;
    refreshInput();
  }

  function navigate(tabId) {
    searchInput.value = "";
    applySettingsSearch();
    activateTab(tabId);
  }

  function syncSlider(key) {
    const s = SLIDER_DEFAULTS[key];
    const min = Number(s.input.min);
    const max = Number(s.input.max);
    const val = Number(s.input.value);
    const pct = ((val - min) / (max - min)) * 100;
    s.input.style.setProperty("--pct", `${Math.max(0, Math.min(100, pct))}%`);
    s.label.textContent = val === s.def ? "По умолчанию" : `${val}${s.suffix}`;
    if (key === "shadow") {
      moduleViews.get("launcher")?.preview.style.setProperty("--shadow-opacity", String(val / 100));
    }
    if (key === "launchpadScale") {
      document.documentElement.style.setProperty("--launchpad-scale", String(val / 100));
    }
  }

  function syncAllSliders() {
    Object.keys(SLIDER_DEFAULTS).forEach(syncSlider);
  }

  // В предпросмотр попадают только переменные палитры, без стилей окна настроек.
  const previewVars = {
    bg: "bg", elev: "bg-elevated", border: "border", radius: "radius-window",
    text: "text", muted: "text-muted", accent: "accent", sel: "bg-selected",
    "sel-text": "text-selected",
  };

  function loadThemes(available) {
    themes.clear();
    for (const { id, label, css } of available) {
      const sheet = new CSSStyleSheet();
      sheet.replaceSync(css);
      const vars = {};
      for (const rule of sheet.cssRules) {
        if (rule.selectorText !== ":root") continue;
        for (const [name, prop] of Object.entries(previewVars)) {
          const value = rule.style.getPropertyValue("--" + prop).trim();
          if (value && CSS.supports(name === "radius" ? "border-radius" : "color", value)) {
            vars[name] = value;
          }
        }
      }
      themes.set(id, { id, title: label, vars });
    }
  }

  function fillThemes(select, selected, inherit = false) {
    select.replaceChildren();
    if (inherit) select.add(new Option("Общая тема", ""));
    for (const [id, theme] of themes) select.add(new Option(theme.title, id));
    if (selected && !themes.has(selected)) select.add(new Option(selected + " (нет файла)", selected));
    if (selected || inherit) select.value = selected || "";
  }

  async function refreshThemes() {
    if (!currentConfig) return;
    try {
      const available = await invoke("list_themes");
      loadThemes(available);
      fillThemes(el.theme, el.theme.value);
      for (const { select } of moduleViews.values()) {
        if (select) fillThemes(select, select.value, true);
      }
      updatePreview();
    } catch (err) {
      showSaveStatus("Не удалось обновить темы: " + err, "error");
    }
  }

  function addPreview(host) {
    host.append(document.getElementById("preview-template").content.cloneNode(true));
  }

  const isWin7 = theme => ["win7", "win7-dark"].includes(theme?.id);

  function paintPreview(host, theme) {
    for (const name of Object.keys(previewVars)) {
      host.style.setProperty("--pv-" + name, theme?.vars[name] || "");
    }
    host.classList.toggle("pv-hide-uwp", !el.uwpBadge.checked);
    const frost = ["frost-panel", "frost-panel-dark"].includes(theme?.id);
    host.classList.toggle("pv-start", frost || ["start-graphite", "aurora-launchpad"].includes(theme?.id));
    host.classList.toggle("pv-frost", frost);
    host.classList.toggle("pv-win7", isWin7(theme));
    host.classList.toggle("pv-win7-dark", theme?.id === "win7-dark");
    host.classList.toggle("pv-frost-dark", theme?.id === "frost-panel-dark");
    host.classList.toggle("pv-launchpad", theme?.id === "aurora-launchpad");
    host.querySelector(".pv-search span:last-child").textContent =
      isWin7(theme) ? "Найти программы и файлы" : frost ? "Приложения" : theme?.id === "aurora-launchpad" ? "Поиск" : "Поиск программ…";
  }

  const barField = id => document.getElementById("bar-" + id);
  const barChecks = ["cpu", "gpu", "ram", "temperatures"];
  const samples = [["cpu", "CPU", "24%"], ["gpu", "GPU", "16%"], ["ram", "RAM", "51%"],
    ["temperatures", "CPU °", "52°C"], ["temperatures", "GPU °", "46°C"]];
  const defaultOrder = samples.map(([,label]) => label);
  let barOrder = [...defaultOrder], barOffset = 0;
  const editBar = barField("edit");
  function setEditing(on) {
    editBar.setAttribute("aria-pressed", String(on));
    editBar.textContent = on ? "Готово" : "Двигать на панели";
  }
  function finishBarEdit() {
    if (editBar.getAttribute("aria-pressed") !== "true") return;
    setEditing(false);
    invoke("edit_widgets", { layout: null }).catch(console.error);
  }
  function setLayout(layout) {
    barOrder = [...new Set([...(layout.order || []), ...defaultOrder])].filter(id => defaultOrder.includes(id));
    barOffset = layout.offset || 0;
    barField("side").value = layout.right ? "right" : "left";
  }
  editBar.addEventListener("click", async () => {
    if (editBar.getAttribute("aria-pressed") === "true") return finishBarEdit();
    try {
      await invoke("edit_widgets", { layout: barSettings() });
      setEditing(true);
    } catch (e) { showSaveStatus(String(e), "error"); }
  });
  window.__TAURI__.event.listen("widget-edit-ended", () => setEditing(false));
  window.__TAURI__.event.listen("widget-layout", ({payload}) => {
    setLayout(payload);
    updatePreview();
    markDirty();
  });
  barField("reset").addEventListener("click", () => {
    finishBarEdit();
    setLayout({right:false});
    updatePreview();
    markDirty();
  });
  barField("side").addEventListener("input", () => { barOffset = 0; });
  document.addEventListener("keydown", e => {
    if (e.key === "Escape") finishBarEdit();
  });
  function barSettings() {
    return {
      ...Object.fromEntries(barChecks.map(key => [key, barField(key).checked])),
      all_monitors: barField("monitors").checked,
      right: barField("side").value === "right",
      order: [...barOrder],
      offset: barOffset,
      overflow: barField("overflow").value,
      interval: Number(barField("interval").value)
    };
  }

  function paintBar(host) {
    const cfg = barSettings();
    barField("explain").textContent = {
      compact: "Сократить интервалы между показателями. Если места всё равно мало, временно скрыть виджеты.",
      move: "Сначала попробовать другую сторону, затем компактный вид. Если обе стороны заняты, временно скрыть виджеты.",
      hide: "Скрыть весь блок до освобождения места на выбранной стороне."
    }[cfg.overflow];
    host.className = "module-preview bar-preview" + (cfg.right ? " right" : "");
    const group = element("div", "bar-samples");
    for (const label of barOrder) {
      const [key, , value] = samples.find(item => item[1] === label);
      if (!cfg[key]) continue;
      const sample = element("span", "");
      sample.dataset.indicator = label;
      sample.title = "Перетащите, чтобы изменить порядок";
      sample.append(element("small", "", label), value);
      group.append(sample);
    }
    if (!group.childElementCount) group.textContent = "Выберите показатели";
    host.replaceChildren(group, element("span", "bar-apps"), element("span", "bar-clock", "12:45"));
    host.title = "Пример панели задач с условными показаниями";
  }
  barField("settings").addEventListener("input", () => { finishBarEdit(); updatePreview(); });

  function attachIndicatorDrag(host) {
    let drag;
    const cancel = () => {
      if (!drag) return;
      drag.item.classList.remove("dragging");
      drag.item.style.transform = "";
      drag.target?.classList.remove("target");
      drag = null;
    };
    host.addEventListener("pointerdown", e => {
      const item = e.target.closest("[data-indicator]");
      if (!item || e.button !== 0 || drag) return;
      e.preventDefault();
      host.setPointerCapture(e.pointerId);
      drag = {item, id:e.pointerId, x:e.clientX, rects:[...item.parentElement.children].map(node => [node,node.getBoundingClientRect()])};
    });
    host.addEventListener("pointermove", e => {
      if (!drag || e.pointerId !== drag.id) return;
      drag.item.classList.add("dragging");
      drag.item.style.transform = `translateX(${e.clientX - drag.x}px)`;
      drag.target?.classList.remove("target");
      drag.target = drag.rects.find(([,r]) => e.clientX >= r.left-3 && e.clientX <= r.right+3 && e.clientY >= r.top && e.clientY <= r.bottom)?.[0];
      drag.target?.classList.add("target");
    });
    host.addEventListener("pointerup", e => {
      if (!drag || e.pointerId !== drag.id) return;
      const {item, target, rects} = drag;
      cancel();
      if (!target || target === item) return;
      const visible = rects.map(([node]) => node.dataset.indicator);
      const from = visible.indexOf(item.dataset.indicator), to = visible.indexOf(target.dataset.indicator);
      visible.splice(to, 0, visible.splice(from,1)[0]);
      let i = 0;
      barOrder = barOrder.map(id => visible.includes(id) ? visible[i++] : id);
      finishBarEdit();
      updatePreview();
      markDirty();
    });
    host.addEventListener("lostpointercapture", cancel);
    window.addEventListener("blur", cancel);
    document.addEventListener("keydown", e => { if (e.key === "Escape") cancel(); });
  }

  function updatePreview() {
    const global = themes.get(el.theme.value) || themes.get("dark-minimal");
    paintPreview(globalPreview, global);
    for (const view of moduleViews.values()) {
      if (!view.select) {
        paintBar(view.preview);
        continue;
      }
      const own = themes.get(view.select.value);
      const effective = own || global;
      if (view.sizePreset) {
        const frost = ["frost-panel", "frost-panel-dark"].includes(effective?.id);
        const full = effective?.id === "aurora-launchpad";
        const classic = isWin7(effective);
        view.sizePreset.hidden = !classic && !frost && effective?.id !== "start-graphite";
        const sizeButton = view.sizePreset.querySelector("button");
        const [width, height] = classic ? [420, 500] : frost ? [590, 510] : [640, 720];
        sizeButton.textContent = `Применить ${width} × ${height}`;
        sizeButton.dataset.width = width;
        sizeButton.dataset.height = height;
        view.gridOptions.hidden = !full && (!frost || el.displayMode.value === "all");
        view.gridOptions.querySelector("span").textContent = full ? "На весь монитор" : "Только закреплённые";
        view.gridOptions.querySelector("button").hidden = el.displayMode.value === "all";
        document.getElementById("launcher-shadow").hidden = full;
        document.getElementById("launchpad-scale").hidden = !full;
        el.backdrop.closest(".group-card").hidden = frost;
        el.width.closest(".group-card").hidden = full;
        el.position.closest(".field-row").hidden = full;
        el.pinnedLayout.closest(".field-row").hidden = full || frost || classic;
      }
      paintPreview(view.preview, effective);
      view.select.options[0].text = "Общая тема · " + (global?.title || "Default dark");
      view.summaryText.textContent = own ? own.title : "Общая тема";
      view.summaryText.style.setProperty("--swatch", effective?.vars.accent || "var(--accent)");
      view.dot.style.setProperty("--swatch", effective?.vars.accent || "var(--accent)");
      view.dot.title = effective?.title || "Default dark";
    }
  }

  function refreshModules() {
    let count = 0;
    for (const view of moduleViews.values()) {
      const enabled = view.toggle.checked;
      view.navButton.hidden = !enabled;
      if (view.select) view.summary.hidden = view.dot.hidden = !enabled;
      view.title.disabled = !enabled;
      if (enabled) count++;
    }
    document.getElementById("enabled-caption").textContent =
      count ? "Включённые · " + count : "Нет включённых модулей";
    updatePreview();
  }

  function element(tag, className, text) {
    const node = document.createElement(tag);
    node.className = className;
    if (text) node.textContent = text;
    return node;
  }

  function addModule(m) {
    const card = element("div", "module-card");
    card.dataset.search = m.id;
    const copy = element("div", "module-copy");
    const title = element(m.implemented ? "button" : "div", "module-title", m.name);
    copy.append(title, element("div", "module-sub", m.description));
    card.append(copy);
    if (!m.implemented) {
      document.getElementById("planned-list").append(card);
      return;
    }

    const tabId = "module-" + m.id;
    const toggle = element("input", "module-toggle");
    toggle.type = "checkbox";
    toggle.setAttribute("role", "switch");
    toggle.setAttribute("aria-label", m.name);
    toggle.checked = m.enabled;
    toggle.addEventListener("change", refreshModules);
    const dot = element("span", "theme-dot");
    title.addEventListener("click", () => navigate(tabId));
    if (m.id !== "bar") card.append(dot);
    card.append(toggle);
    el.modulesList.append(card);

    const navButton = element("button", "nav-btn");
    navButton.dataset.tab = tabId;
    const icon = document.querySelector(m.id === "launcher" ? ".sidebar-search svg" : "[data-tab=modules] svg").cloneNode(true);
    icon.removeAttribute("class");
    navButton.append(icon, element("span", "", m.name));
    document.getElementById("module-nav").append(navButton);

    const page = document.getElementById("module-template").content.firstElementChild.cloneNode(true);
    page.id = "tab-" + tabId;
    page.querySelector("h1").textContent = m.name;
    const preview = page.querySelector(".module-preview");
    let select = null;
    if (m.id === "bar") {
      attachIndicatorDrag(preview);
      page.querySelector(".module-theme").closest(".field-row").remove();
    } else {
      addPreview(preview);
      select = page.querySelector(".module-theme");
      fillThemes(select, currentConfig.module_themes?.[m.id], true);
      select.addEventListener("change", updatePreview);
    }
    let sizePreset, gridOptions;
    if (m.id === "launcher") {
      sizePreset = element("div", "field-row");
      sizePreset.hidden = true;
      const button = element("button", "btn-secondary", "Применить 640 × 720");
      button.type = "button";
      button.addEventListener("click", () => {
        el.width.value = button.dataset.width;
        el.height.value = button.dataset.height;
        syncSlider("width");
        syncSlider("height");
        markDirty();
        if (!autosave.checked) {
          showSaveStatus(`Размер ${el.width.value} × ${el.height.value} применится после сохранения`);
        }
      });
      sizePreset.append(element("span", "field-label", "Рекомендуемый размер"), button);
      gridOptions = element("div", "field-row");
      const showAll = element("button", "btn-secondary", "Показывать все приложения");
      showAll.type = "button";
      showAll.addEventListener("click", () => {
        el.displayMode.value = "all";
        updatePreview();
        markDirty();
      });
      gridOptions.append(element("span", "field-label"), showAll);
      select.closest(".group-card").append(sizePreset, gridOptions,
        document.getElementById("launchpad-scale"), document.getElementById("launcher-shadow"));
    }
    const settings = document.getElementById(m.id + "-settings");
    if (settings) {
      page.append(settings);
      settings.hidden = false;
    }
    main.append(page);

    const summary = element("button", "module-card");
    const summaryText = element("span", "theme-name");
    summary.append(element("span", "module-title", m.name), summaryText);
    summary.addEventListener("click", () => navigate(tabId));
    if (select) document.getElementById("theme-summary").append(summary);
    moduleViews.set(m.id, { toggle, navButton, title, preview, select, sizePreset, gridOptions, summary, summaryText, dot });
  }

  function addPathRow(key, value) {
    const row = document.createElement("div");
    row.className = "path-row";
    const k = document.createElement("span");
    k.className = "path-key";
    k.textContent = key;
    const v = document.createElement("code");
    v.textContent = value;
    row.append(k, v);
    el.pathsInfo.appendChild(row);
  }

  // Живой поиск по настройкам (как в ShareX)
  function applySettingsSearch() {
    const q = searchInput.value.trim().toLowerCase();
    const navBtns = nav.querySelectorAll(".nav-btn:not([hidden])");
    const rows = Array.from(document.querySelectorAll("[data-search]"));
    if (!q) {
      navBtns.forEach((b) => b.classList.remove("filtered-out"));
      rows.forEach((r) => r.classList.remove("search-match", "search-dim"));
      return;
    }

    let firstMatchingTab = null;
    navBtns.forEach((btn) => {
      const tab = document.getElementById(`tab-${btn.dataset.tab}`);
      const tabRows = Array.from(tab.querySelectorAll("[data-search]"));
      const tabText = btn.textContent.toLowerCase();
      let tabHasMatch = tabText.includes(q);
      tabRows.forEach((r) => {
        const hay = `${r.dataset.search} ${r.textContent}`.toLowerCase();
        const hit = hay.includes(q);
        r.classList.toggle("search-match", hit);
        r.classList.toggle("search-dim", !hit);
        if (hit) tabHasMatch = true;
      });
      btn.classList.toggle("filtered-out", !tabHasMatch);
      if (tabHasMatch && !firstMatchingTab) firstMatchingTab = btn.dataset.tab;
    });
    if (firstMatchingTab) {
      activateTab(firstMatchingTab);
      const match = main.querySelector(".tab.active .search-match");
      const details = match?.closest("details");
      if (details) details.open = true;
      match?.scrollIntoView({ block: "nearest" });
    }
  }

  nav.addEventListener("click", (e) => {
    const button = e.target.closest(".nav-btn");
    if (button) navigate(button.dataset.tab);
  });

  Object.keys(SLIDER_DEFAULTS).forEach((key) => {
    SLIDER_DEFAULTS[key].input.addEventListener("input", () => syncSlider(key));
  });

  for (const [id, [enter, exit]] of Object.entries(launcherMotion.styles)) {
    el.enter.add(new Option(enter, id));
    el.exit.add(new Option(exit, id));
  }

  function syncMotion() {
    el.enterDuration.disabled = el.enter.value === "none";
    el.exitDuration.disabled = el.exit.value === "none";
    document.getElementById("preview-motion").disabled = el.enterDuration.disabled && el.exitDuration.disabled;
  }
  el.enter.addEventListener("change", syncMotion);
  el.exit.addEventListener("change", syncMotion);

  let previewRun = 0;
  async function previewMotion() {
    const run = ++previewRun;
    const node = moduleViews.get("launcher").preview.querySelector(".pv-window");
    node.scrollIntoView({ block: "nearest" });
    await launcherMotion.play(node, el.enter.value, Number(el.enterDuration.value), true);
    await new Promise(resolve => setTimeout(resolve, 450));
    if (run !== previewRun) return;
    await launcherMotion.play(node, el.exit.value, Number(el.exitDuration.value), false, true);
    await new Promise(resolve => setTimeout(resolve, 200));
    if (run === previewRun) launcherMotion.play(node, "none", 0, true);
  }
  document.getElementById("preview-motion").addEventListener("click", previewMotion);

  el.theme.addEventListener("change", updatePreview);
  el.displayMode.addEventListener("change", updatePreview);
  el.uwpBadge.addEventListener("change", updatePreview);
  window.addEventListener("focus", refreshThemes);
  searchInput.addEventListener("input", applySettingsSearch);
  searchInput.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      searchInput.value = "";
      applySettingsSearch();
    }
  });

  document.getElementById("btn-reset-window").addEventListener("click", () => {
    el.width.value = SLIDER_DEFAULTS.width.def;
    el.height.value = SLIDER_DEFAULTS.height.def;
    el.offsetY.value = SLIDER_DEFAULTS.offsetY.def;
    syncAllSliders();
    markDirty();
  });

  async function init() {
    const [cfg, available, modules, paths] = await Promise.all([
      invoke("get_config"),
      invoke("list_themes"),
      invoke("get_modules"),
      invoke("get_paths_info"),
    ]);

    currentConfig = cfg;
    version.textContent = "v" + paths.version;
    historyText = paths.changelog;
    loadThemes(available);
    addPreview(globalPreview);
    modules.forEach(addModule);
    document.getElementById("planned").hidden = !modules.some((m) => !m.implemented);
    restoreForm(cfg);
    activateTab("modules");
    syncSaveControls();

    el.pathsInfo.innerHTML = "";
    addPathRow("Проиндексировано:", `${paths.appCount} программ`);
    addPathRow("Конфиг:", paths.configDir);
    addPathRow("Темы:", paths.themesDir);
    addPathRow("Кэш иконок:", paths.iconsDir);

    updateStatus.textContent = "Установлена версия " + paths.version;
    if (checkUpdates.checked) runUpdate(true);
  }

  function syncAnimations() {
    document.body.classList.toggle("animated", animations.checked);
  }
  animations.addEventListener("input", syncAnimations);

  function restoreForm(cfg) {
    for (const key of barChecks) barField(key).checked = cfg.bar[key];
    barField("monitors").checked = cfg.bar.all_monitors;
    finishBarEdit();
    setLayout(cfg.bar);
    barField("overflow").value = cfg.bar.overflow;
    barField("interval").value = cfg.bar.interval;
    el.autostart.checked = !!cfg.general.autostart;
    autosave.checked = cfg.general.autosave;
    animations.checked = cfg.general.settings_animations;
    syncAnimations();
    checkUpdates.checked = cfg.general.check_updates;
    autoUpdate.checked = cfg.general.auto_update;
    syncUpdateOptions();
    el.hideUninstallers.checked = !!cfg.general.hide_uninstallers;
    el.uwpBadge.checked = !!cfg.general.show_uwp_badge;
    el.pinIcon.checked = cfg.general.show_pin_icon;
    el.powerButtons.checked = cfg.general.show_power_buttons !== false;
    el.displayMode.value = cfg.general.display_mode || "all";
    el.pinnedLayout.value = cfg.general.pinned_layout || "grid";
    el.maxResults.value = cfg.general.max_results;

    recorder.set(cfg.hotkey.combo);
    el.winHook.checked = !!cfg.hotkey.intercept_win_key;
    el.startBtnHook.checked = !!cfg.hotkey.intercept_start_button;
    inputMode.value = el.winHook.checked || el.startBtnHook.checked ? "start" : "shortcut";
    syncInputMode();
    el.hideFullscreen.checked = !!cfg.general.hide_in_fullscreen;
    el.blacklist.value = (cfg.general.process_blacklist || []).join("\n");

    el.position.value = cfg.window.position;
    el.monitor.value = cfg.window.monitor;
    el.backdrop.value = cfg.window.backdrop || "none";
    el.shadow.value = cfg.window.shadow_strength ?? 35;
    el.launchpadScale.value = cfg.window.launchpad_scale ?? 75;
    el.enter.value = cfg.window.enter_animation ?? "zoom";
    el.exit.value = cfg.window.exit_animation ?? "fade";
    el.enterDuration.value = cfg.window.enter_animation_ms ?? 160;
    el.exitDuration.value = cfg.window.exit_animation_ms ?? 160;
    syncMotion();
    el.width.value = cfg.window.width;
    el.height.value = cfg.window.max_height;
    el.offsetY.value = cfg.window.offset_y;

    fillThemes(el.theme, cfg.window.theme);
    for (const [id, view] of moduleViews) {
      view.toggle.checked = cfg.modules[id] ?? (id === "launcher");
      if (view.select) fillThemes(view.select, cfg.module_themes?.[id], true);
      if (!view.toggle.checked && view.navButton.classList.contains("active")) navigate("modules");
    }
    refreshModules();
    syncAllSliders();
  }

  function syncSaveControls() {
    const busy = !currentConfig || saving || main.inert;
    autosave.disabled = busy;
    discardButton.disabled = busy || !dirty;
    saveButton.disabled = busy || autosave.checked;
    saveButton.title = autosave.checked ? "Изменения сохраняются автоматически" : "";
  }

  function showSaveStatus(message, kind = "info") {
    clearTimeout(statusTimer);
    saveStatus.dataset.kind = kind;
    saveStatus.textContent = message;
    if (kind === "success") {
      statusTimer = setTimeout(() => (saveStatus.textContent = ""), 2500);
    }
  }

  async function saveChanges() {
    if (!currentConfig || saving || main.inert) return;
    clearTimeout(autosaveTimer);
    const snapshot = revision;
    const blacklist = el.blacklist.value
      .split(/\r?\n/)
      .map((s) => s.trim())
      .filter(Boolean);

    const modules = { ...currentConfig.modules };
    const module_themes = { ...currentConfig.module_themes };
    for (const [id, view] of moduleViews) {
      modules[id] = view.toggle.checked;
      if (view.select?.value) module_themes[id] = view.select.value;
      else delete module_themes[id];
    }

    const updated = {
      ...currentConfig,
      modules,
      module_themes,
      bar: barSettings(),
      general: {
        ...currentConfig.general,
        autostart: el.autostart.checked,
        autosave: autosave.checked,
        settings_animations: animations.checked,
        show_pin_icon: el.pinIcon.checked,
        check_updates: checkUpdates.checked,
        auto_update: checkUpdates.checked && autoUpdate.checked,
        hide_uninstallers: el.hideUninstallers.checked,
        show_uwp_badge: el.uwpBadge.checked,
        show_power_buttons: el.powerButtons.checked,
        display_mode: el.displayMode.value || "all",
        pinned_layout: el.pinnedLayout.value || "grid",
        max_results: Math.max(10, Math.min(300, Number(el.maxResults.value) || 60)),
        hide_in_fullscreen: el.hideFullscreen.checked,
        process_blacklist: blacklist,
      },
      hotkey: {
        combo: el.hotkey.value.trim() || "Alt+Space",
        intercept_win_key: inputMode.value === "start" && el.winHook.checked,
        intercept_start_button: inputMode.value === "start" && el.startBtnHook.checked,
      },
      window: {
        position: el.position.value,
        monitor: el.monitor.value,
        width: Math.max(420, Math.min(1200, Number(el.width.value) || 660)),
        max_height: Math.max(320, Math.min(1000, Number(el.height.value) || 540)),
        offset_y: Number(el.offsetY.value) || 0,
        theme: el.theme.value || "sharex-emerald",
        backdrop: el.backdrop.value || "none",
        shadow_strength: Number(el.shadow.value),
        launchpad_scale: Number(el.launchpadScale.value),
        enter_animation: el.enter.value,
        exit_animation: el.exit.value,
        enter_animation_ms: Number(el.enterDuration.value),
        exit_animation_ms: Number(el.exitDuration.value),
      },
    };

    try {
      saving = true;
      syncSaveControls();
      showSaveStatus("Сохранение…");
      await invoke("save_config", { newConfig: updated });
      currentConfig = updated;
      refreshInput();
      if (revision !== snapshot) return;
      dirty = false;
      showSaveStatus("Сохранено и применено", "success");
    } catch (err) {
      showSaveStatus(`Ошибка: ${err}`, "error");
    } finally {
      saving = false;
      syncSaveControls();
      if (revision !== snapshot && autosave.checked) scheduleSave();
    }
  }

  function scheduleSave() {
    clearTimeout(autosaveTimer);
    autosaveTimer = setTimeout(saveChanges, 450);
  }
  saveButton.addEventListener("click", saveChanges);
  autosave.addEventListener("change", () => {
    markDirty();
    saveChanges();
  });
  discardButton.addEventListener("click", () => {
    if (!currentConfig || saving) return;
    clearTimeout(autosaveTimer);
    restoreForm(currentConfig);
    dirty = false;
    syncSaveControls();
    showSaveStatus("Изменения отменены", "success");
  });

  document.getElementById("btn-open-config").addEventListener("click", () => {
    invoke("open_config_folder");
  });
  document.getElementById("btn-open-themes").addEventListener("click", () => {
    invoke("open_themes_folder");
  });
  function markDirty() {
    if (!currentConfig) return;
    revision++;
    dirty = true;
    syncSaveControls();
    showSaveStatus(autosave.checked ? "Сохранение…" : "Есть несохранённые изменения");
    if (autosave.checked) scheduleSave();
  }
  main.addEventListener("input", markDirty);
  init().catch((err) => {
    showSaveStatus("Ошибка загрузки настроек: " + err, "error");
  });
})();
