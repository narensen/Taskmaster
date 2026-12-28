// Runs inside the page. Drives one scene at a time and reports the time between painted frames.
(async () => {
  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const until = async (f, ms = 15000) => { const t = performance.now(); while (!f()) { if (performance.now() - t > ms) throw new Error("waited too long for " + f); await sleep(20); } return f(); };
  const $ = (s) => document.querySelector(s);
  const report = (o) => window.webkit.messageHandlers.bench.postMessage(JSON.stringify(o));
  const go = (p) => { history.pushState(null, "", p); dispatchEvent(new PopStateEvent("popstate")); };
  async function frames(ms, each) {
    const gaps = []; let last = 0; const start = performance.now();
    await new Promise((done) => {
      const tick = (now) => {
        if (last) gaps.push(now - last);
        last = now;
        if (each) each(now - start);
        if (performance.now() - start < ms) requestAnimationFrame(tick); else done();
      };
      requestAnimationFrame(tick);
    });
    const s = [...gaps].sort((a, b) => a - b), at = (q) => +(s[Math.min(s.length - 1, Math.floor(s.length * q))] ?? 0).toFixed(1);
    return { fps: Math.round(gaps.length / (ms / 1000)), p50: at(0.5), p95: at(0.95), p99: at(0.99), worst: at(1), slow: gaps.filter((g) => g > 17).length };
  }
  const scene = async (name, ms, each) => { report({ mark: name }); const r = await frames(ms, each); report({ scene: name, ...r }); };
  // A hand on the wheel: the world holds still for that, but not for a page that scrolls by itself.
  const wheel = (box, top) => { box.dispatchEvent(new WheelEvent("wheel", { bubbles: true, deltaY: top - box.scrollTop })); box.scrollTop = top; };
  const type = (box, text) => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(box, text);
    box.dispatchEvent(new Event("input", { bubbles: true }));
  };
  // A pretend microphone with a voice that rises and falls, so the line, the body and the meter all move.
  const scene_talk = async () => {
    const node = { connect() {}, disconnect() {} };
    window.AudioWorkletNode = undefined;
    window.AudioContext = window.webkitAudioContext = class {
      state = "running"; currentTime = 0; destination = node;
      resume() { return Promise.resolve(); } close() { return Promise.resolve(); }
      createMediaStreamSource() { return node; } createGain() { return { ...node, gain: { value: 1 } }; }
      createAnalyser() { return { ...node, fftSize: 256, getByteTimeDomainData(b) { const v = 14 + 10 * Math.sin(performance.now() / 180); for (let i = 0; i < b.length; i++) b[i] = 128 + (i % 2 ? v : -v); } }; }
    };
    Object.defineProperty(navigator, "mediaDevices", { value: { getUserMedia: async () => ({ getTracks: () => [], getAudioTracks: () => [] }) }, configurable: true });
    $('[data-testid="talk-btn"]').click();
    await sleep(900);
    const wave = $(".tm-talk path[vector-effect]"), from = wave?.getAttribute("d");
    await scene("talk", 2500);
    if (!$(".tm-talk .tm-world-canvas.is-warm") && wave?.getAttribute("d") === from) report({ error: "the talk line did not move" });
  };
  try {
    report({ first_paint_ms: Math.round(performance.getEntriesByType("paint").find((p) => p.name === "first-contentful-paint")?.startTime ?? 0) });
    await until(() => document.querySelectorAll('[data-testid="bot-reply"]').length >= 2);
    // Painted, not only put together.
    await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
    report({ ready_ms: Math.round(performance.now()) });
    await until(() => $(".tm-world-canvas.is-warm") || $(".tm-world-flat"));
    report({ world_ms: Math.round(performance.now()) });
    await sleep(1200);
    await scene("idle", 3000);
    // The camera flies to another island every 1.1 s.
    if ($(".tm-world-canvas.is-warm")) {
      const stops = document.querySelectorAll(".tm-rail-bot");
      let stop = 0, leave = 0;
      await scene("fly", 5500, (t) => { if (t >= leave) { leave += 1100; stops[++stop % 5].click(); } });
      stops[0].click();
      await sleep(1200);
      await scene("rest", 2500);
    }
    const box = $(".tm-room-scroll");
    // Read back through older turns, so the transcript is a long one.
    for (let i = 0; i < 4; i++) { $(".tm-older-row button")?.click(); await sleep(500); }
    report({ turns: document.querySelectorAll(".tm-turn").length, nodes: document.querySelectorAll("*").length });
    const span = box.scrollHeight - box.clientHeight;
    await scene("scroll", 4000, (t) => { wheel(box, span * (0.5 + 0.5 * Math.cos(t / 900))); });
    const area = $("textarea");
    area.focus();
    const waits = [];
    let n = 0, next = 0;
    await scene("type", 3000, (t) => {
      if (t < next) return;
      next = t + 40;
      const from = performance.now();
      type(area, "hello there ".repeat(1 + (n++ % 12)) + n);
      waits.push(performance.now() - from);
    });
    waits.sort((a, b) => a - b);
    report({ key_ms_p50: +waits[Math.floor(waits.length / 2)].toFixed(1), key_ms_p95: +waits[Math.floor(waits.length * 0.95)].toFixed(1) });
    type(area, "");
    box.scrollTop = box.scrollHeight;
    await fetch("/bench/stream-on", { method: "POST" });
    document.dispatchEvent(new Event("visibilitychange"));
    await until(() => document.querySelector(".tm-turn.is-active"));
    await sleep(1500);
    await scene("stream", 5000);
    await scene("stream+scroll", 3000, (t) => { wheel(box, box.scrollHeight - box.clientHeight - 600 * (1 + Math.sin(t / 300))); });
    const hops = [];
    for (const [path, want] of [["/needs", "needs-page"], ["/promises", "promises-page"], ["/settings/engines", "settings-page"], ["/bot/scout-bot", "bot-room"], ["/", "bot-room"]].concat([["/needs", "needs-page"], ["/", "bot-room"]])) {
      const from = performance.now();
      go(path);
      await until(() => $(`[data-testid="${want}"]`) || $(".tm-page"));
      await new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)));
      hops.push([path, Math.round(performance.now() - from)]);
      await sleep(350);
    }
    report({ switch_ms: hops });
    await fetch("/bench/stream-off", { method: "POST" });
    await sleep(600);
    await scene_talk();
  } catch (e) { report({ error: String(e && e.stack || e) }); }
  report({ done: true });
})();
