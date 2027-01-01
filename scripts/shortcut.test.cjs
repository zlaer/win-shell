// node --test scripts/shortcut.test.cjs
const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const source = fs.readFileSync(path.join(__dirname, "../ui/shortcut.js"), "utf8");

function setup() {
  const handlers = {};
  const node = {
    append() {}, replaceChildren() {}, setAttribute() {},
    addEventListener(name, fn) { handlers[name] = fn; },
    focus() {}, querySelector() { return this; },
  };
  const error = {};
  const document = {
    createElement() { return {}; },
    getElementById(id) { return id === "shortcut-error" ? error : {}; },
    activeElement: node,
  };
  const recorder = vm.runInNewContext(source + "\nshortcutRecorder", {
    document, window: { addEventListener() {} }, setTimeout() {}, clearTimeout() {},
  });
  const changes = [];
  const control = recorder.attach(node, async (cmd, args) => {
    if (cmd === "check_shortcut" && args.combo === "Ctrl+J") throw "Занято";
  }, (name, fn) => { handlers[name] = fn; }, () => changes.push(node.value));
  control.set("Alt+Space");
  function key(code, mods = {}, type = "keydown") {
    return handlers[type]({ code, ...mods, preventDefault() {}, stopPropagation() {} });
  }
  return { handlers, key, changes, node, error, recorder };
}

test("single function key, Alt+Space, physical Cyrillic layout and max three keys", () => {
  const { chord } = setup().recorder;
  assert.equal(chord({ code: "F8" }).combo, "F8");
  assert.equal(chord({ code: "Space", altKey: true }).combo, "Alt+Space");
  assert.equal(chord({ code: "", key: " ", altKey: true }).combo, "Alt+Space");
  assert.equal(chord({ keyCode: 75, key: "Л", ctrlKey: true, shiftKey: true }).combo, "Ctrl+Shift+K");
  assert.equal(chord({ code: "Unidentified", key: "Control", ctrlKey: true }).preview[0], "Ctrl");
  assert.equal(chord({ code: "KeyK", key: "Л", ctrlKey: true, shiftKey: true }).combo, "Ctrl+Shift+K");
  assert.ok(chord({ code: "KeyK", ctrlKey: true, shiftKey: true, altKey: true }).error);
  assert.ok(chord({ code: "KeyK" }).error);
});

test("commit on release only, ignore repeats and never save four keys", async () => {
  const { handlers, key, changes } = setup();
  handlers.click();
  key("ControlLeft", { ctrlKey: true });
  key("KeyK", { ctrlKey: true, shiftKey: true });
  key("KeyK", { ctrlKey: true, shiftKey: true, repeat: true });
  assert.deepEqual(changes, []);
  await key("KeyK", {}, "keyup");
  assert.deepEqual(changes, ["Ctrl+Shift+K"]);
  handlers.click();
  key("KeyK", { ctrlKey: true, shiftKey: true, altKey: true });
  await key("KeyK", {}, "keyup");
  assert.deepEqual(changes, ["Ctrl+Shift+K"]);
});

test("Esc, blur, a conflict or the current registered shortcut preserve the binding", async () => {
  const { handlers, key, changes, node, error } = setup();
  handlers.click();
  key("F7");
  key("Escape");
  handlers.click();
  key("F6");
  handlers.blur();
  handlers.click();
  key("KeyJ", { ctrlKey: true });
  await key("KeyJ", {}, "keyup");
  assert.equal(error.textContent, "Занято");
  handlers.click();
  handlers["shortcut-pressed"]({payload:"Alt+Space"});
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(node.value, "Alt+Space");
  assert.deepEqual(changes, []);
});
