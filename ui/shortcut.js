// Запись слушает только кнопку в настройках. В конфиге остаётся строка RegisterHotKey.
const shortcutRecorder = (() => {
  const modifier = /^(Control|Shift|Alt|Meta)(Left|Right)?$/;
  const fnKey = /^F([1-9]|1\d|2[0-4])$/;
  const special = new Set([
    "Space", "Tab", "Enter", "Backspace", "Pause", "PageUp", "PageDown", "Home", "End",
    "Insert", "Delete", "NumpadAdd", "NumpadSubtract", "NumpadMultiply", "NumpadDivide",
    "NumpadDecimal", "Semicolon", "Equal", "Comma", "Minus", "Period", "Slash", "Backquote",
    "BracketLeft", "Backslash", "BracketRight", "Quote",
  ]);
  const labels = {
    Space: "Пробел", Left: "←", Right: "→", Up: "↑", Down: "↓",
    Semicolon: ";", Equal: "=", Comma: ",", Minus: "−", Period: ".", Slash: "/",
    Backquote: "\u0060", BracketLeft: "[", BracketRight: "]", Backslash: "\\", Quote: "'",
    NumpadAdd: "Num +", NumpadSubtract: "Num −", NumpadMultiply: "Num ×",
    NumpadDivide: "Num /", NumpadDecimal: "Num .",
  };

  function keyCode(e) {
    // У некоторых клавиатур и средств доступности WebView2 не заполняет code.
    if (e.code && e.code !== "Unidentified") return e.code;
    if (e.key === " " || e.keyCode === 32) return "Space";
    if (e.keyCode >= 65 && e.keyCode <= 90) return "Key" + String.fromCharCode(e.keyCode);
    if (e.keyCode >= 48 && e.keyCode <= 57) return "Digit" + String.fromCharCode(e.keyCode);
    if (e.keyCode >= 96 && e.keyCode <= 105) return "Numpad" + (e.keyCode - 96);
    if (e.keyCode >= 112 && e.keyCode <= 135) return "F" + (e.keyCode - 111);
    if (/^[a-z]$/i.test(e.key)) return "Key" + e.key.toUpperCase();
    return e.key || "";
  }

  function chord(e) {
    const keys = [];
    if (e.ctrlKey) keys.push("Ctrl");
    if (e.altKey) keys.push("Alt");
    if (e.shiftKey) keys.push("Shift");
    if (e.metaKey) keys.push("Win");
    const code = keyCode(e);
    if (keys.length > 2) return { error: "Не более двух модификаторов и одной основной клавиши." };
    if (modifier.test(code)) return { preview: keys };
    let key;
    if (/^Key[A-Z]$/.test(code)) key = code.slice(3);
    else if (/^Digit\d$/.test(code)) key = code.slice(5);
    else if (/^Arrow(Left|Right|Up|Down)$/.test(code)) key = code.slice(5);
    else if (code === "NumpadEnter") key = "Enter";
    else if (special.has(code) || fnKey.test(code) || /^Numpad\d$/.test(code)) key = code;
    else return { error: "Эта клавиша не поддерживается. Попробуйте другую." };
    if (!keys.length && !fnKey.test(key) && key !== "Pause") {
      return { error: "Удерживайте Ctrl, Alt, Shift или Win. Отдельно можно нажать F-клавишу или Pause." };
    }
    return { combo: [...keys, key].join("+") };
  }

  function attach(button, invoke, listen, changed) {
    const keys = button.querySelector("#shortcut-keys");
    const hint = document.getElementById("shortcut-hint");
    const error = document.getElementById("shortcut-error");
    const defaultHint = hint.textContent;
    let active = false;
    let candidate = "";
    let invalid = false;
    let timer;
    let generation = 0;
    let checking = false;

    function render(parts) {
      keys.replaceChildren();
      for (const key of parts) {
        if (keys.childElementCount) keys.append("+");
        const cap = document.createElement("kbd");
        cap.textContent = labels[key] || key;
        keys.append(cap);
      }
      if (!parts.length) keys.textContent = "Нажмите клавиши…";
    }

    function feedback(message = "") {
      error.textContent = message;
      error.hidden = !message;
    }

    function stop(message = "") {
      generation++;
      clearTimeout(timer);
      if (active) invoke("capture_shortcut", { active: false }).catch(() => {});
      active = checking = invalid = false;
      candidate = "";
      button.setAttribute("aria-pressed", "false");
      hint.textContent = defaultHint;
      feedback(message);
      render(button.value.split("+").map(part => part.trim()));
    }

    async function accept(combo) {
      if (!active || checking) return;
      const attempt = generation;
      checking = true;
      try {
        await invoke("check_shortcut", { combo });
        if (attempt !== generation) return;
        const previous = button.value;
        button.value = combo;
        stop();
        if (combo !== previous) changed();
      } catch (err) {
        if (attempt === generation) stop(String(err));
      }
    }

    button.addEventListener("click", () => {
      if (active) return stop();
      button.focus({ preventScroll: true });
      active = true;
      const attempt = ++generation;
      feedback();
      button.setAttribute("aria-pressed", "true");
      hint.textContent = "До 3 клавиш · Esc для отмены";
      render([]);
      timer = setTimeout(() => stop(), 25000);
      invoke("capture_shortcut", { active: true }).catch(err => {
        if (attempt === generation) stop(String(err));
      });
    });

    button.addEventListener("keydown", e => {
      if (!active) return;
      e.preventDefault();
      e.stopPropagation();
      if (keyCode(e) === "Escape") return stop();
      if (e.repeat || checking || invalid) return;
      const result = chord(e);
      if (result.error || candidate) {
        invalid = true;
        candidate = "";
        feedback(result.error || "Выберите только одну основную клавишу.");
        return;
      }
      feedback();
      candidate = result.combo || "";
      render(result.preview || candidate.split("+"));
    });

    button.addEventListener("keyup", e => {
      if (!active) return;
      e.preventDefault();
      e.stopPropagation();
      if (checking) return;
      if (candidate) return accept(candidate);
      if (e.ctrlKey || e.altKey || e.shiftKey || e.metaKey) return;
      invalid = false;
      render([]);
    });

    // Уже назначенное сочетание Windows доставляет приложению как WM_HOTKEY.
    listen("shortcut-pressed", ({ payload }) => {
      if (active && document.activeElement === button) accept(payload);
    });
    button.addEventListener("blur", () => { if (active) stop(); });
    window.addEventListener("blur", () => { if (active) stop(); });
    return { set(combo) { button.value = combo || "Alt+Space"; stop(); } };
  }
  return { attach, chord };
})();

