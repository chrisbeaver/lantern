// Lightbar demo on the landing page's terminal: steps through the main menu by itself,
// and once the screen has focus, ← → ↑ ↓ move the bar and a hotkey jumps to its command.
(() => {
  const screen = document.querySelector(".screen");
  if (!screen) return;
  const items = [...screen.querySelectorAll(".item")].sort((a, b) => a.dataset.i - b.dataset.i);
  const bar = screen.querySelector("#lb");
  const desc = screen.querySelector("#lbdesc");
  if (!items.length || !bar || !desc) return;

  const width = Math.max(...items.map((el) => el.dataset.label.length)) + 2;
  let current = 0;
  let timer = null;

  function select(i) {
    items[current].classList.remove("on");
    current = (i + items.length) % items.length;
    const el = items[current];
    el.classList.add("on");
    bar.textContent = ` ${el.dataset.label} `.padEnd(width);
    desc.textContent = `  ${el.dataset.desc}`.padEnd(30);
  }

  function autoplay() {
    stop();
    timer = setInterval(() => select(current + 1), 1400);
  }
  function stop() {
    if (timer) clearInterval(timer);
    timer = null;
  }

  select(0);
  if (!matchMedia("(prefers-reduced-motion: reduce)").matches) autoplay();

  screen.addEventListener("keydown", (e) => {
    const k = e.key;
    let handled = true;
    if (k === "ArrowRight" || k === "ArrowDown") select(current + 1);
    else if (k === "ArrowLeft" || k === "ArrowUp") select(current - 1);
    else if (k === "Enter") flash();
    else if (k.length === 1) {
      const hit = items.findIndex((el) => el.dataset.key.toLowerCase() === k.toLowerCase());
      if (hit >= 0) { select(hit); flash(); } else handled = false;
    } else handled = false;
    if (handled) { e.preventDefault(); stop(); }
  });
  screen.addEventListener("click", () => { stop(); screen.focus(); });
  screen.addEventListener("blur", autoplay);

  function flash() {
    bar.classList.add("run");
    setTimeout(() => bar.classList.remove("run"), 220);
  }
})();
