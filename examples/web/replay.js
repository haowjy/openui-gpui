import init, { fixture_names, launch, begin, push, finish, set_dark } from "./openui_web_demo.js";

const fixture = document.querySelector("#fixture");
const speed = document.querySelector("#speed");
const replay = document.querySelector("#replay");
const showAll = document.querySelector("#show-all");
const dark = document.querySelector("#dark");
const status = document.querySelector("#status");
const loading = document.querySelector("#loading");
const download = document.querySelector("#download");
const downloadSize = document.querySelector("#download-size");
const params = new URLSearchParams(location.search);
let chunks = [];
let next = 0;
let timer;
let startup;

function fail(error) {
  clearTimeout(timer);
  clearTimeout(startup);
  loading.hidden = true;
  status.textContent = "Replay unavailable";
  for (const control of [fixture, speed, replay, showAll, dark]) control.disabled = true;
  console.error(error);
}

function complete() {
  finish();
  showAll.disabled = true;
  status.textContent = "Complete";
}

function step() {
  try {
    push(chunks[next++]);
    if (next === chunks.length) complete();
    else timer = setTimeout(step, Number(speed.value));
  } catch (error) {
    fail(error);
  }
}

function play() {
  clearTimeout(timer);
  chunks = begin(Number(fixture.value));
  next = 0;
  showAll.disabled = false;
  status.textContent = "Streaming";
  step();
}

function changeTheme() {
  document.documentElement.style.colorScheme = dark.checked ? "dark" : "light";
  set_dark(dark.checked);
}

async function loadRenderer() {
  // A host's Content-Length can describe compressed wire bytes. Fetch exposes the decoded
  // stream, so compare against the actual uncompressed module size from the same build.
  const response = await fetch("./openui_web_demo_bg.wasm");
  if (!response.ok) throw new Error(`Renderer could not load: HTTP ${response.status}`);
  const total = WASM_SIZE;
  let received = 0;
  const mb = bytes => (bytes / 1e6).toFixed(1);
  const progress = () => {
    download.value = received;
    downloadSize.textContent = `${mb(received)} / ${mb(total)} MB`;
  };
  download.max = total;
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

try {
  const [, icons] = await Promise.all([loadRenderer(), fetch("./assets/icons.json").then(response => {
    if (!response.ok) throw new Error(`Icons could not load: HTTP ${response.status}`);
    return response.text();
  })]);
  const names = fixture_names();
  names.forEach((name, index) => {
    const label = name.replace(/^example-/, "").replaceAll("-", " ");
    fixture.add(new Option(label[0].toUpperCase() + label.slice(1), index));
  });
  fixture.selectedIndex = Math.max(0, names.indexOf(params.get("fixture") ?? "agent-control"));
  dark.checked = matchMedia("(prefers-color-scheme: dark)").matches;
  // GPUI handles graphics initialization asynchronously and reports backend failures on the page.
  startup = setTimeout(() => fail(new Error("GPUI window did not open")), 15000);
  launch(params.get("backend") ?? "webgl2", icons, () => queueMicrotask(() => {
    clearTimeout(startup);
    loading.hidden = true;
    try {
      for (const control of [fixture, speed, replay, dark]) control.disabled = false;
      fixture.addEventListener("change", play);
      replay.addEventListener("click", play);
      dark.addEventListener("change", changeTheme);
      showAll.addEventListener("click", () => {
        clearTimeout(timer);
        try {
          push(chunks.slice(next).join(""));
          complete();
        } catch (error) {
          fail(error);
        }
      });
      changeTheme();
      play();
    } catch (error) {
      fail(error);
    }
  }), fail);
} catch (error) {
  fail(error);
}
