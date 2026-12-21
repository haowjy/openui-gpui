import init, {
  launch, ask, restart, push, finish, stop, set_dark, scroll_to, wheel_scrolls_page, canvas_focused,
} from "./openui_web_demo.js";

const $ = selector => document.querySelector(selector);
const root = document.documentElement;
const params = new URLSearchParams(location.search);
const cards = [...document.querySelectorAll(".card")];
const prompts = cards.map(card => ({ fixture: card.dataset.fixture, question: card.querySelector(".q").textContent }));
const narrow = matchMedia("(max-width: 760px)");

let ready = false;
let queued = null; // A prompt picked before the renderer loaded.
let run = null; // The latest answer: its chunks, how far it got, and its timings.
let timer;
let stats;
// The transcript follows the end of the answer until the reader scrolls up; reaching the bottom
// again, or the jump button, resumes it.
let following = true;
let jumping = false; // A smooth scroll to the end is under way.
let lastTop = 0;

const scroller = $("#scroller");
const track = $("#track");
const jump = $("#jump");
// The same files index.html declares with @font-face, so the page fetches each once.
const fonts = ["Inter-Regular", "Inter-Italic", "Inter-Medium", "Inter-SemiBold", "Inter-Bold", "JetBrainsMono-Regular"];

// Chrome's device emulation (DevTools device mode, automation with a device scale factor) reports
// devicePixelContentBoxSize in CSS pixels while devicePixelRatio is the emulated one. GPUI sizes its
// layout from the two, so it would draw everything that many times too large. Real screens and
// browser zoom report device pixels; only a size that disagrees with devicePixelRatio is replaced.
const deviceBox = Object.getOwnPropertyDescriptor(ResizeObserverEntry.prototype, "devicePixelContentBoxSize");
if (deviceBox) {
  Object.defineProperty(ResizeObserverEntry.prototype, "devicePixelContentBoxSize", {
    configurable: true,
    get() {
      const sizes = deviceBox.get.call(this);
      const [css] = this.contentBoxSize;
      const [inlineSize, blockSize] = [css.inlineSize * devicePixelRatio, css.blockSize * devicePixelRatio];
      if (Math.abs(sizes[0].inlineSize - inlineSize) <= 1 && Math.abs(sizes[0].blockSize - blockSize) <= 1) return sizes;
      return [{ inlineSize: Math.round(inlineSize), blockSize: Math.round(blockSize) }];
    },
  });
}

// GPUI draws inside requestAnimationFrame. Time the callbacks that draw newly pushed text: that is
// the renderer's own cost per streamed frame, separate from the timer that feeds it.
let drawPending = false;
const requestFrame = window.requestAnimationFrame.bind(window);
window.requestAnimationFrame = callback => requestFrame(time => {
  if (!drawPending || !run) return callback(time);
  drawPending = false;
  const start = performance.now();
  try {
    callback(time);
  } finally {
    run.frames.push(performance.now() - start);
  }
});

// The slider is logarithmic: 40 to 2,000 characters per second.
const charsPerSecond = () => Math.round(40 * 50 ** (Number($("#speed").value) / 100));
function describeSpeed() {
  const text = `${charsPerSecond().toLocaleString()} characters per second`;
  $("#speed").setAttribute("aria-valuetext", text);
  $("#speed").title = text;
}

function setTheme(dark) {
  root.dataset.theme = dark ? "dark" : "light";
  const button = $("#theme");
  button.setAttribute("aria-pressed", dark);
  if (ready) set_dark(dark);
}

function showSource(on) {
  document.body.classList.toggle("with-source", on && $("#landing").hidden);
  $("#lang").checked = on;
}

function p95(values) {
  if (!values.length) return null;
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.min(sorted.length - 1, Math.floor(sorted.length * 0.95))];
}

function updateStats() {
  if (!run) return;
  const seconds = ((run.ended ?? performance.now()) - run.started) / 1000;
  const rate = seconds > 0 ? Math.round(run.received / seconds) : 0;
  const frame = p95(run.frames);
  $("#stats").textContent = [
    `${run.received.toLocaleString()} chars`,
    `${seconds.toFixed(1)} s`,
    `${rate.toLocaleString()} chars/s`,
    frame === null ? null : `frame p95 ${frame.toFixed(1)} ms`,
    run.status,
  ].filter(Boolean).join(" · ");
}

const distanceFromEnd = () => scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop;

function showJump() {
  jump.hidden = following || !run || distanceFromEnd() < 48;
}

// GPUI reports the transcript's laid-out height during its frame; this must not call back into it.
function layout(height) {
  track.style.height = `${height}px`;
  if (jumping) scroller.scrollTo({ top: scroller.scrollHeight, behavior: "smooth" });
  else if (following) scroller.scrollTop = scroller.scrollHeight;
  showJump();
}

function onScroll() {
  const top = scroller.scrollTop;
  if (ready) scroll_to(top);
  if (distanceFromEnd() < 2) {
    following = true;
    jumping = false;
  } else if (!jumping && top < lastTop - 1) {
    following = false;
  }
  lastTop = top;
  showJump();
}

function jumpToLatest() {
  following = jumping = true;
  showJump();
  scroller.scrollTo({ top: scroller.scrollHeight, behavior: "smooth" });
}

// Wheel and trackpad scrolling go to the browser, which scrolls #scroller with its own momentum;
// stopping them here keeps them from GPUI's canvas listener. GPUI still gets sideways scrolls (wide
// tables and code scroll inside the canvas) and any wheel over something it drew above the
// transcript, such as a dialog or an open dropdown.
function onWheel(event) {
  if (!ready) return;
  if (!event.ctrlKey) {
    if (Math.abs(event.deltaX) > Math.abs(event.deltaY)) return;
    if (!wheel_scrolls_page()) return;
  }
  event.stopPropagation();
  if (event.deltaY < 0) {
    following = jumping = false;
    showJump();
  }
}

// Keys that page the transcript when the canvas has focus. GPUI receives keys in a hidden textarea,
// where the browser would move a caret instead of scrolling. GPUI's own handling comes first: a
// key it used is marked defaultPrevented. GPUI takes Space as typed text whatever has focus, so Space
// is caught before GPUI sees it and pages only while nothing in the canvas has focus.
function pageKeys(event) {
  if (event.defaultPrevented || !ready || !$("#landing").hidden || event.altKey || event.ctrlKey || event.metaKey) return;
  const target = event.target;
  if (target !== document.body && target.tagName !== "TEXTAREA") return;
  const page = scroller.clientHeight * 0.875;
  const by = {
    PageDown: page, PageUp: -page, ArrowDown: 40, ArrowUp: -40, " ": event.shiftKey ? -page : page,
  }[event.key];
  if (event.key === " " && target.tagName === "TEXTAREA" && canvas_focused()) return;
  if (by !== undefined) scroller.scrollBy({ top: by, behavior: "smooth" });
  else if (event.key === "Home") scroller.scrollTo({ top: 0, behavior: "smooth" });
  else if (event.key === "End") jumpToLatest();
  else return;
  event.preventDefault();
  event.stopPropagation();
}

function setStreaming(streaming) {
  document.body.classList.toggle("streaming", streaming);
  const send = $("#send");
  send.disabled = !streaming;
  send.classList.toggle("stop", streaming);
  send.textContent = streaming ? "Stop" : "Send";
  send.title = streaming ? "Stop the answer where it is" : "";
}

function end(status) {
  clearTimeout(timer);
  clearInterval(stats);
  run.status = status;
  run.ended = performance.now();
  setStreaming(false);
  updateStats();
}

// Feeds the recorded chunks at the slider's speed. Chunks owed since the last tick go in one push,
// so a throttled timer never slows the replay below the chosen rate.
function tick() {
  const now = performance.now();
  run.budget += (now - run.last) * charsPerSecond() / 1000;
  run.last = now;
  let text = "";
  while (run.next < run.chunks.length && run.budget >= run.chunks[run.next].length) {
    run.budget -= run.chunks[run.next].length;
    text += run.chunks[run.next++];
  }
  if (text) {
    push(text);
    drawPending = true;
    run.received += text.length;
    const code = $("#code");
    const following = code.scrollHeight - code.scrollTop - code.clientHeight < 24;
    code.append(text);
    if (following) code.scrollTop = code.scrollHeight;
  }
  if (run.next === run.chunks.length) {
    finish();
    end("done");
    return;
  }
  const owed = run.chunks[run.next].length - run.budget;
  timer = setTimeout(tick, Math.max(8, owed * 1000 / charsPerSecond()));
}

function play() {
  clearTimeout(timer);
  clearInterval(stats);
  Object.assign(run, { next: 0, received: 0, budget: 0, frames: [], status: "streaming", ended: undefined });
  run.started = run.last = performance.now();
  following = true;
  jumping = false;
  $("#code").textContent = "";
  setStreaming(true);
  updateStats();
  stats = setInterval(updateStats, 200);
  tick();
}

function pick(prompt) {
  if (!ready) {
    queued = prompt;
    for (const card of cards) card.setAttribute("aria-pressed", card.dataset.fixture === prompt.fixture);
    return;
  }
  if (run?.status === "streaming") {
    stop();
    end("stopped");
  }
  const chunks = ask(prompt.fixture, prompt.question);
  if (!chunks) throw new Error(`No recording named ${prompt.fixture}`);
  run = { ...prompt, chunks };
  $("#landing").hidden = true;
  $("#more").hidden = false;
  $("#replay").hidden = false;
  for (const chip of document.querySelectorAll(".chip")) chip.hidden = chip.dataset.fixture === prompt.fixture;
  showSource($("#lang").checked);
  play();
}

function fail(error) {
  clearTimeout(timer);
  clearInterval(stats);
  const load = $("#load");
  load.hidden = false;
  load.classList.add("failed");
  load.textContent = "Renderer failed to load";
  $("#loadbar").hidden = true;
  const message = $("#load-error");
  message.hidden = false;
  message.textContent = `The renderer couldn't start in this browser (${error?.message ?? error}). ` +
    "It needs WebGL2 and WebAssembly; reload to try again.";
  for (const card of cards) card.disabled = true;
  console.error(error);
}

async function loadRenderer() {
  // A host's Content-Length can describe compressed wire bytes. Fetch exposes the decoded
  // stream, so compare against the actual uncompressed module size from the same build.
  const response = await fetch("./openui_web_demo_bg.wasm");
  if (!response.ok) throw new Error(`HTTP ${response.status} for the renderer module`);
  const total = WASM_SIZE;
  let received = 0;
  const bar = $("#loadbar");
  const detail = $("#load-detail");
  const progress = () => {
    bar.value = received / total;
    detail.textContent = ` · ${(received / 1e6).toFixed(1)} of ${(total / 1e6).toFixed(1)} MB`;
  };
  progress();
  const body = response.body.pipeThrough(new TransformStream({
    transform(chunk, controller) {
      received += chunk.byteLength;
      progress();
      controller.enqueue(chunk);
    },
  }));
  await init({ module_or_path: new Response(body, { headers: response.headers }) });
}

// GPUI appends its canvas to <body>; it belongs in the conversation's scroll area.
function adoptCanvas() {
  const canvas = document.querySelector("body > canvas");
  if (canvas) track.append(canvas);
}

function started() {
  ready = true;
  adoptCanvas();
  $("#load").hidden = true;
  $("#loadbar").hidden = true;
  for (const card of cards) card.removeAttribute("aria-pressed");
  const requested = prompts.find(prompt => prompt.fixture === params.get("fixture"));
  if (queued ?? requested) pick(queued ?? requested);
}

// The page works before the module arrives: theme, speed and the panel toggle only touch HTML,
// and a picked question waits for the renderer.
for (const [index, card] of cards.entries()) card.addEventListener("click", () => pick(prompts[index]));
const chips = $("#chips");
for (const prompt of prompts) {
  const chip = document.createElement("button");
  chip.className = "chip";
  chip.dataset.fixture = prompt.fixture;
  chip.textContent = prompt.question;
  chip.addEventListener("click", () => pick(prompt));
  chips.append(chip);
}
$("#theme").addEventListener("click", () => setTheme(root.dataset.theme !== "dark"));
$("#lang").addEventListener("change", event => showSource(event.target.checked));
$("#speed").addEventListener("input", describeSpeed);
scroller.addEventListener("scroll", onScroll, { passive: true });
scroller.addEventListener("scrollend", () => { jumping = false; });
scroller.addEventListener("wheel", onWheel, { capture: true, passive: true });
jump.addEventListener("click", jumpToLatest);
addEventListener("keydown", event => { if (event.key === " ") pageKeys(event); }, true);
addEventListener("keydown", event => { if (event.key !== " ") pageKeys(event); });
$("#replay").addEventListener("click", () => {
  if (!run) return;
  restart();
  play();
});
$("#send").addEventListener("click", () => {
  if (run?.status !== "streaming") return;
  stop();
  end("stopped");
});
// The full hint doesn't fit beside the buttons on a phone.
if (narrow.matches) $("#prompt").placeholder = "Recorded answers only";
describeSpeed();
setTheme(root.dataset.theme === "dark");
showSource(!narrow.matches);

try {
  const asset = async (path, read) => {
    const response = await fetch(path);
    if (!response.ok) throw new Error(`HTTP ${response.status} for ${path}`);
    return read(response);
  };
  const [, icons, ...files] = await Promise.all([
    loadRenderer(),
    asset("./assets/icons.json", response => response.text()),
    ...fonts.map(name => asset(`./assets/fonts/${name}.ttf`, async response => new Uint8Array(await response.arrayBuffer()))),
  ]);
  // GPUI handles graphics initialization asynchronously and reports backend failures on the page.
  const timeout = setTimeout(() => fail(new Error("the GPUI window did not open")), 15000);
  launch(params.get("backend") ?? "webgl2", icons, files, root.dataset.theme === "dark", layout, () => queueMicrotask(() => {
    clearTimeout(timeout);
    try {
      started();
    } catch (error) {
      fail(error);
    }
  }), error => {
    clearTimeout(timeout);
    fail(error);
  });
  adoptCanvas();
} catch (error) {
  fail(error);
}
