// Перетаскиваем только видимые закрепления. До отпускания кнопки
// меняется лишь раскладка, исходные индексы и список приложений неизменны.
const pinDrag = (() => {
  function move(items, from, to) {
    const next = items.slice();
    next.splice(to, 0, next.splice(from, 1)[0]);
    return next;
  }

  function nearest(slots, x, y) {
    let best = -1;
    let distance = Infinity;
    slots.forEach((rect, i) => {
      const dx = x - rect.left - rect.width / 2;
      const dy = y - rect.top - rect.height / 2;
      const d = dx * dx + dy * dy;
      if (d < distance) {
        best = i;
        distance = d;
      }
    });
    return best;
  }

  function attach(grid, content, { read, previewPage, finish }) {
    let drag = null;
    let frame = 0;
    let suppressClick = false;

    function start(e) {
      if (drag || e.button !== 0 || !e.isPrimary || e.pointerType === "touch") return;
      const tile = e.target.closest("[data-index]");
      if (!tile || tile.parentNode !== grid) return;
      const view = read();
      const from = Number(tile.dataset.index);
      if (!view || view.count < 2 || from >= view.count) return;
      drag = {
        ...view, id: e.pointerId, tile, from, to: from, x: e.clientX, y: e.clientY,
        originX: e.clientX, originY: e.clientY, edge: 0, valid: false,
      };
      // Не отдаём фокус из поиска при нажатии на плитку.
      e.preventDefault();
    }

    function lift(d) {
      const icon = d.tile.querySelector("img,.fallback-icon");
      const rect = icon.getBoundingClientRect();
      const ghost = icon.cloneNode(true);
      ghost.classList.add("pin-ghost");
      ghost.setAttribute("aria-hidden", "true");
      ghost.style.width = rect.width + "px";
      ghost.style.height = rect.height + "px";
      ghost.style.fontSize = getComputedStyle(icon).fontSize;
      ghost.style.borderRadius = getComputedStyle(icon).borderRadius;
      document.body.append(ghost);
      d.ghost = ghost;
      grid.setPointerCapture(d.id);
      d.tile.classList.remove("selected");
      d.tile.classList.add("pin-slot");
      document.body.classList.add("moving-pin");
      suppressClick = true;
      frame = requestAnimationFrame(tick);
    }

    function update(d) {
      d.ghost.style.transform = "translate3d(" + d.x + "px," + d.y + "px,0) translate(-50%,-50%) scale(1.1)";
      const viewport = content.getBoundingClientRect();
      const first = d.page * d.size;
      const tiles = Array.from(grid.children).slice(0, d.count - first);
      const slots = tiles.map(tile => tile.getBoundingClientRect());
      const box = grid.getBoundingClientRect();
      const last = slots[slots.length - 1];
      d.valid = !!last && d.x >= box.left && d.x <= box.right &&
        d.y >= Math.max(viewport.top, box.top) && d.y <= Math.min(viewport.bottom, last.bottom + 5);
      if (!d.valid) return;
      const to = first + nearest(slots, d.x, d.y);
      if (to === d.to) return;
      const dest = tiles[to - first];
      grid.insertBefore(d.tile, to > d.to ? dest.nextSibling : dest);
      d.to = to;
      if (matchMedia("(prefers-reduced-motion: reduce)").matches) return;
      // Анимируем содержимое, оставляя области попадания на местах.
      for (let i = 0; i < tiles.length; i++) {
        const node = tiles[i];
        if (node === d.tile) continue;
        const rect = node.getBoundingClientRect();
        const dx = slots[i].left - rect.left, dy = slots[i].top - rect.top;
        if (!dx && !dy) continue;
        for (const child of node.children) {
          child.animate([{ transform: "translate(" + dx + "px," + dy + "px)" }, { transform: "none" }],
            { duration: 145, easing: "cubic-bezier(.2,.8,.2,1)" });
        }
      }
    }

    function tick(now) {
      const d = drag;
      if (!d?.ghost) return;
      const box = content.getBoundingClientRect();
      if (d.paged) {
        const edge = d.x < 40 ? -1 : d.x > innerWidth - 40 ? 1 : 0;
        if (edge !== d.edge) { d.edge = edge; d.since = now; }
        const next = d.page + edge;
        if (edge && now - d.since > 500 && next >= 0 && next * d.size < d.count) {
          d.since = now;
          d.page = next;
          d.to = edge > 0 ? next * d.size : (next + 1) * d.size - 1;
          previewPage(next, d.from, d.to);
          d.tile = grid.children[d.to % d.size];
          d.tile.classList.add("pin-slot");
          update(d);
        }
      } else if (d.x >= box.left && d.x <= box.right && d.y >= box.top && d.y <= box.bottom) {
        const delta = Math.max(0, d.y - box.bottom + 34) - Math.max(0, box.top + 34 - d.y);
        if (delta) {
          const before = content.scrollTop;
          content.scrollTop += delta * 0.32;
          if (before !== content.scrollTop) update(d);
        }
      }
      frame = requestAnimationFrame(tick);
    }

    function end(commit, redraw = true) {
      const d = drag;
      drag = null;
      if (!d?.ghost) return;
      cancelAnimationFrame(frame);
      d.ghost.remove();
      d.tile.classList.remove("pin-slot");
      document.body.classList.remove("moving-pin");
      if (grid.hasPointerCapture(d.id)) grid.releasePointerCapture(d.id);
      if (redraw) finish(d.from, commit && d.valid ? d.to : d.from);
    }

    document.addEventListener("pointerdown", () => { suppressClick = false; }, true);
    grid.addEventListener("pointerdown", start);
    document.addEventListener("pointermove", e => {
      const d = drag;
      if (!d || e.pointerId !== d.id) return;
      if (!(e.buttons & 1)) return end(false);
      d.x = e.clientX;
      d.y = e.clientY;
      if (!d.ghost) {
        if (Math.hypot(d.x - d.originX, d.y - d.originY) < 6) return;
        lift(d);
      }
      e.stopPropagation();
      update(d);
    }, true);
    document.addEventListener("pointerup", e => {
      if (drag?.id !== e.pointerId || e.button !== 0) return;
      if (drag.ghost) {
        drag.x = e.clientX;
        drag.y = e.clientY;
        update(drag);
      }
      end(true);
    }, true);
    document.addEventListener("click", e => {
      if (!suppressClick || !e.detail) return;
      suppressClick = false;
      e.preventDefault();
      e.stopImmediatePropagation();
    }, true);
    document.addEventListener("pointercancel", e => {
      if (drag?.id === e.pointerId) end(false);
    }, true);
    grid.addEventListener("lostpointercapture", e => {
      if (drag?.id === e.pointerId && e.target === grid) end(false);
    });
    window.addEventListener("blur", () => end(false));
    return { cancel: (redraw = true) => end(false, redraw), moving: () => !!drag?.ghost };
  }

  return { attach, move, nearest };
})();
