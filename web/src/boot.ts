/** Fades the opening screen out once there is something finished behind it: the island in place, or a page without one. */
export function liftBoot() {
  const boot = document.getElementById("tm-boot");
  if (!boot) return;
  const end = performance.now() + 1100;
  const look = () => {
    const pane = document.querySelector(".tm-world");
    const done = pane ? pane.querySelector(".tm-world-flat, .tm-world-canvas.is-warm") : document.getElementById("root")?.firstElementChild;
    if (!done && performance.now() < end) {
      if (!document.hidden && typeof window.requestAnimationFrame === "function") {
        window.requestAnimationFrame(look);
      } else {
        window.setTimeout(look, 40);
      }
      return;
    }
    boot.setAttribute("aria-hidden", "true");
    boot.classList.add("is-leaving");
    window.setTimeout(() => boot.remove(), 440);
  };
  look();
}
