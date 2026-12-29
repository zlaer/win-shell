// Одинаковые эффекты в лаунчере и миниатюре настроек.
const launcherMotion = (() => {
  const styles = {
    none: ["Без анимации", "Без анимации", "none"],
    fade: ["Проявление", "Затухание", "none"],
    zoom: ["Увеличение", "Уменьшение", "scale(.92)"],
    bottom: ["Снизу", "Вниз", "translateY(32px)"],
    top: ["Сверху", "Вверх", "translateY(-32px)"],
    left: ["Слева", "Влево", "translateX(-40px)"],
    right: ["Справа", "Вправо", "translateX(40px)"],
  };
  // Движение начинается с разгона и мягко останавливается при появлении.
  // При закрытии меню набирает скорость, оставаясь видимым до конца движения.
  const enter = {
    motion: "cubic-bezier(.18,0,.12,1)",
    opacity: "cubic-bezier(.08,.65,.16,1)",
  };
  const exit = {
    motion: "cubic-bezier(.52,0,.84,.42)",
    opacity: "cubic-bezier(.68,0,.92,.35)",
  };
  const running = new WeakMap();

  function play(node, effect, duration, opening, hold = false, base = null) {
    const previous = running.get(node);
    let start;
    if (previous?.playState === "running") {
      const { opacity, transform } = getComputedStyle(node);
      start = { opacity, transform };
    }
    previous?.cancel();
    running.delete(node);
    if (base) {
      running.get(base)?.cancel();
      running.delete(base);
      // Сохраняем конечный кадр между скрытием HWND и следующим открытием.
      base.style.opacity = opening ? "0" : "1";
      node.style.opacity = opening ? "1" : "0";
    }
    if (effect === "none" || !Object.hasOwn(styles, effect)) return Promise.resolve();
    const hidden = { opacity: 0, transform: styles[effect][2] };
    const visible = { opacity: 1, transform: "none" };
    const from = start || (opening ? hidden : visible);
    const to = opening ? visible : hidden;
    const curve = opening ? enter : exit;
    const fade = effect === "fade" ? curve.motion : curve.opacity;
    const timing = {
      duration,
      fill: hold ? "both" : "backwards",
    };
    // У подложки та же кривая, но обратная прозрачность и нет смещения.
    if (base) {
      const shade = base.animate(
        [{ opacity: 1 - from.opacity }, { opacity: 1 - to.opacity }],
        { ...timing, easing: fade }
      );
      running.set(base, shade);
    }
    // Отдельные начальные кадры задают кривую каждому свойству на одной шкале времени.
    const animation = node.animate([
      { offset: 0, transform: from.transform, easing: curve.motion },
      { offset: 0, opacity: from.opacity, easing: fade },
      { offset: 1, ...to },
    ], timing);
    running.set(node, animation);
    return animation.finished.catch(() => {});
  }
  return { styles, play };
})();
