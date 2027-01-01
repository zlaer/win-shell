// node --test scripts/pin-drag.test.cjs
const assert = require("node:assert/strict");
const test = require("node:test");
const vm = require("node:vm");
const fs = require("node:fs");
const path = require("node:path");
const source = fs.readFileSync(path.join(__dirname, "../ui/pin-drag.js"), "utf8");

function gridTest({ columns = 3, paged = false, count = 6 } = {}) {
  const handlers = {}, saved = [], pages = [];
  let tick;
  const classes = { add() {}, remove() {} };
  const events = { addEventListener(type, fn) { handlers[type] = fn; } };
  const drag = vm.runInNewContext(source + "\npinDrag", {
    document: { ...events, body: { append() {}, classList: classes } }, window: events,
    getComputedStyle: () => ({}), requestAnimationFrame: fn => { tick = fn; return 1; },
    cancelAnimationFrame() {}, matchMedia: () => ({ matches: true }), innerWidth: 300,
  });
  const grid = {
    ...events, children: [], scrollTop: 0,
    getBoundingClientRect: () => ({ top: 0, bottom: 600, left: 0, right: 300 }),
    setPointerCapture() {}, hasPointerCapture() { return false; },
    insertBefore(item, ref) {
      this.children.splice(this.children.indexOf(item), 1);
      this.children.splice(ref ? this.children.indexOf(ref) : this.children.length, 0, item);
    },
  };
  function tile(index) {
    return {
      parentNode: grid, classList: classes, dataset: { index }, closest() { return this; },
      get nextSibling() { return grid.children[grid.children.indexOf(this) + 1]; },
      querySelector() { return this; }, cloneNode: () => ({classList:classes, style:{}, setAttribute(){}, remove(){}}),
      getBoundingClientRect() {
        const pos = grid.children.indexOf(this);
        return {left: (pos % columns) * 100, top: Math.floor(pos / columns) * 100,
          bottom: Math.floor(pos / columns) * 100 + 100, width: 100, height: 100};
      },
    };
  }
  grid.children = Array.from({length: paged ? 3 : 6}, (_, i) => tile(i));
  const actions = drag.attach(grid, grid, {
    read: () => ({count, page:0, size: paged ? 3 : 6, paged}),
    previewPage(page, from, to) {
      pages.push(page);
      grid.children = drag.move([0,1,2,3,4,5], from, to).slice(page * 3, page * 3 + 3).map(tile);
    },
    finish(from, to) {
      saved.push([from, to]);
      grid.children = grid.children.map((_, i) => tile(i));
    },
  });
  const send = (type, x, y, i = 0) => handlers[type]({
    pointerId: 1, isPrimary:true, button:0, buttons:1, target:grid.children[i],
    clientX:x, clientY:y, stopPropagation(){}, preventDefault(){},
  });
  return {grid, saved, pages, send, actions, tick: now => tick(now), handlers};
}

test("reorder across rows and prevent accidental launch", () => {
  const t = gridTest();
  t.send("pointerdown", 50, 50);
  t.send("pointermove", 150, 150);
  assert.deepEqual(t.grid.children.map(v => v.dataset.index), [1,2,3,4,0,5]);
  t.send("pointerup", 150, 150);
  assert.deepEqual(t.saved, [[0,4]]);
  let prevented = false;
  t.handlers.click({detail:1, preventDefault(){prevented=true;}, stopImmediatePropagation(){}});
  assert.equal(prevented, true);
});

test("in list mode a small movement stays a click and rows can be moved up", () => {
  const t = gridTest({columns:1});
  t.send("pointerdown", 50, 50);
  t.send("pointermove", 53, 51);
  t.send("pointerup", 53, 51);
  assert.deepEqual(t.saved, []);
  t.send("pointerdown", 50, 350, 3);
  t.send("pointermove", 50, 50);
  t.send("pointerup", 50, 50);
  assert.deepEqual(t.saved, [[3,0]]);
});

test("ignore unpinned apps, cancel on escape, blur or dropping outside", () => {
  const t = gridTest({count:3});
  t.send("pointerdown", 150, 150, 4);
  t.send("pointermove", 50, 50);
  assert.equal(t.actions.moving(), false);
  for (const cancel of [() => t.actions.cancel(), () => t.handlers.blur(), () => t.send("pointerup", 400, 50)]) {
    t.send("pointerdown", 50, 50);
    t.send("pointermove", 250, 50);
    cancel();
    assert.equal(t.actions.moving(), false);
    assert.deepEqual(t.saved.at(-1), [0,0]);
  }
});

test("Launchpad moves between pages of pins when held near an edge", () => {
  const t = gridTest({paged:true});
  t.send("pointerdown", 50, 50);
  t.send("pointermove", 290, 50);
  t.tick(100); t.tick(650);
  t.send("pointerup", 150, 50);
  assert.deepEqual(t.pages, [1]);
  assert.deepEqual(t.saved, [[0,4]]);
});
