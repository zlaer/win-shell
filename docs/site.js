"use strict";

const $ = selector => document.querySelector(selector);
const canvas = $("#ribbons");
const ctx = canvas.getContext("2d");

// A static bundle of curves. Redraw only when the hero changes size.
function drawRibbons() {
  const { width, height } = canvas.getBoundingClientRect();
  const scale = Math.min(2, window.devicePixelRatio || 1);
  canvas.width = width * scale;
  canvas.height = height * scale;
  const stacked = innerWidth <= 890;
  const w = Math.min(width, 1520);
  const x = (width - w) / 2;
  const y = stacked ? height - 525 : 0;
  ctx.setTransform(w * scale / 1440, 0, 0, (height - y) * scale / 650, x * scale, y * scale);
  const edge = x * 1440 / w;
  const glow = ctx.createLinearGradient(0, 0, 1440, 0);
  for (const [stop, alpha] of [[0, 0], [.2, .015], [.33, .09], [.5, .82], [.66, .32], [.8, .77], [1, .95]]) {
    glow.addColorStop(stop, "rgba(36,221,158," + alpha + ")");
  }
  ctx.strokeStyle = glow;
  ctx.globalCompositeOperation = "lighter";
  for (let i = 0; i < 95; i++) {
    const t = i / 94;
    ctx.globalAlpha = .12 + .48 * Math.pow(t, 3);
    ctx.lineWidth = i === 94 ? 1.65 : .85;
    ctx.beginPath();
    ctx.moveTo(-edge, 440 + 170 * t);
    ctx.bezierCurveTo(340, 800 - 120 * t, 520, 315 + 290 * t, 845, 513 - 230 * t);
    ctx.bezierCurveTo(1180, 720 - 770 * t, 1250, 175 + 160 * t, 1470 + edge, 92 + 190 * t);
    ctx.stroke();
  }
  for (let i = 0; i < 43; i++) {
    const t = i / 42;
    ctx.globalAlpha = .05 + .19 * t;
    ctx.beginPath();
    ctx.moveTo(285, 690 + t * 88);
    ctx.bezierCurveTo(800, 425 - 320 * t, 1010, 735 + 65 * t, 1450 + edge, 192 + 245 * t);
    ctx.stroke();
  }
}
if (ctx && window.ResizeObserver) new ResizeObserver(drawRibbons).observe(canvas);

const apps = [
  ["firefox", "Firefox", "браузер"], ["telegram", "Telegram", "телеграм"],
  ["discord", "Discord", "дискорд"], ["spotify", "Spotify", "музыка"],
  ["steam", "Steam", "игры стим"], ["chatgpt", "ChatGPT", "чат"],
  ["explorer", "Проводник", "файлы explorer"], ["terminal", "Терминал", "terminal powershell"],
  ["calc", "Калькулятор", "calculator"], ["notepad", "Блокнот", "notepad"],
  ["store", "Microsoft Store", "магазин"], ["scissors", "Ножницы", "снимок экрана"],
  ["camera", "Камера", "camera"], ["excel", "Excel", "таблицы"],
  ["word", "Word", "документы"], ["powerpoint", "PowerPoint", "презентации"]
];
const query = $("#query");
const results = $("#results");
const feedback = $("#feedback");
let active = 0;

function showChoice(name) {
  feedback.textContent = "Демо · Выбрано «" + name + "»";
}

function makeButton([icon, name], pinned = false) {
  const button = document.createElement("button");
  const img = document.createElement("img");
  img.alt = "";
  img.src = "images/apps/" + icon + ".png";
  button.append(img, name);
  button.title = name;
  button.type = "button";
  if (!pinned) {
    button.className = "result";
    button.insertAdjacentHTML("beforeend", '<svg aria-hidden="true"><use href="#enter"/></svg>');
  }
  button.addEventListener("click", () => {
    if (!pinned) select([...results.children].indexOf(button));
    showChoice(name);
  });
  return button;
}

function select(index) {
  const rows = [...results.querySelectorAll("button")];
  if (!rows.length) return;
  active = (index + rows.length) % rows.length;
  rows.forEach((row, i) => row.classList.toggle("active", i === active));
  const top = rows[active].offsetTop - rows[0].offsetTop;
  const bottom = top + rows[active].offsetHeight;
  if (top < results.scrollTop) results.scrollTop = top;
  if (bottom > results.scrollTop + results.clientHeight) results.scrollTop = bottom - results.clientHeight;
}

// Parse numbers, arithmetic and parentheses without executing user input.
function calculate(source) {
  let i = 0;
  const expr = source.replace(/\s/g, "").replaceAll(",", ".");
  function factor() {
    if (expr[i] === "-") { i++; return -factor(); }
    if (expr[i] === "(") {
      i++;
      const value = sum();
      if (expr[i++] !== ")") return NaN;
      return value;
    }
    const literal = expr.slice(i).match(/^\d+(?:\.\d+)?/);
    if (!literal) return NaN;
    i += literal[0].length;
    return Number(literal[0]);
  }
  function product() {
    let n = factor();
    while (expr[i] === "*" || expr[i] === "/") n = expr[i++] === "*" ? n * factor() : n / factor();
    return n;
  }
  function sum() {
    let n = product();
    while (expr[i] === "+" || expr[i] === "-") n = expr[i++] === "+" ? n + product() : n - product();
    return n;
  }
  const value = sum();
  return i === expr.length && Number.isFinite(value) ? Number(value.toPrecision(12)).toLocaleString("ru-RU", {maximumFractionDigits: 10}) : "";
}

function render() {
  const q = query.value.trim().toLowerCase();
  $(".pins").hidden = !!q;
  $(".reset").hidden = !query.value;
  const label = $("#results-label");
  results.replaceChildren();
  results.scrollTop = 0;
  feedback.textContent = q ? "Esc — сбросить" : "Попробуйте поиск";
  if (q.startsWith("=") || q.startsWith(":")) {
    const calc = q[0] === "=";
    const value = calc ? calculate(q.slice(1)) : "";
    label.textContent = calc ? "Калькулятор" : "Запуск по пути";
    const note = document.createElement("p");
    note.className = value ? "message answer" : "message";
    note.textContent = calc ? value || "Например, = (15 + 5) * 3" : "В win-shell здесь можно ввести путь или команду, например : notepad.exe. На сайте команды не выполняются.";
    results.append(note);
    return;
  }
  const commands = q.startsWith(">");
  const items = commands ? [["terminal", "Настройки win-shell"], ["explorer", "Обновить программы"], ["store", "Перезагрузить тему"]] : apps;
  const needle = commands ? q.slice(1).trim() : q;
  label.textContent = commands ? "Примеры команд" : q ? "Результаты поиска" : "Все программы";
  const matches = q ? items.filter(row => row.join(" ").toLowerCase().includes(needle)) : apps.slice(6, 9);
  matches.forEach(item => results.append(makeButton(item)));
  if (!matches.length) {
    const note = document.createElement("p");
    note.className = "message";
    note.textContent = "В демо нет такой программы. Попробуйте «блокнот» или «калькулятор».";
    results.append(note);
  }
  select(0);
}
apps.slice(0, 6).forEach(item => $("#pinned").append(makeButton(item, true)));
query.addEventListener("input", render);
$(".reset").addEventListener("click", () => {
  query.value = "";
  render();
  query.focus();
});
query.addEventListener("keydown", event => {
  if (event.key === "Escape") $(".reset").click();
  if (event.key === "Enter") results.querySelector(".active")?.click();
  if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault();
    select(active + (event.key === "ArrowDown" ? 1 : -1));
  }
});
render();

const choices = document.querySelectorAll("#choices button");
choices.forEach(button => button.addEventListener("click", () => {
  choices.forEach(item => item.setAttribute("aria-pressed", String(item === button)));
  $("#preview").src = "images/" + button.dataset.theme + ".png";
  $("#preview").alt = "Тема " + button.textContent;
}));

// Static links keep working even if GitHub's API is unavailable or rate-limited.
async function latestRelease() {
  const response = await fetch("https://api.github.com/repos/zlaer/win-shell/releases/latest", {referrerPolicy: "no-referrer"});
  if (!response.ok) return;
  const { tag_name: tag, assets } = await response.json();
  if (!/^v\d+\.\d+\.\d+$/.test(tag)) return;
  const name = "win-shell_" + tag.slice(1) + "_x64-setup.exe";
  const url = "https://github.com/zlaer/win-shell/releases/download/" + tag + "/" + name;
  const file = assets.find(item => item.browser_download_url === url && item.size > 0);
  if (!file) return;
  document.querySelectorAll("[data-download]").forEach(link => link.href = url);
  $("[data-version]").textContent = tag;
  $("[data-size]").textContent = (file.size / 1048576).toFixed(2).replace(".", ",") + " МБ";
}
latestRelease().catch(() => {});
