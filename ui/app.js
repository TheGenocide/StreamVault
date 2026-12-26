"use strict";
const $ = (id) => document.getElementById(id);
const { invoke, convertFileSrc } = window.__TAURI__.core;
function confirmAction(message) {
  const dialog = $("question");
  $("message").textContent = message;
  dialog.returnValue = "";
  return new Promise((resolve) => {
    dialog.onclose = () => resolve(dialog.returnValue === "yes");
    dialog.showModal();
  });
}
const icons = {
  folder: "M2 6q0-2 2-2h6l3 3h7q2 0 2 2v9q0 2-2 2H4q-2 0-2-2z",
  clock: "M3 11a9 9 0 1 1 2 7M3 5v6h6m3-4v6l4 2",
  plus: "M5 12h14M12 5v14",
  trash: "M3 6h18M9 6V3h6v3M6 6l1 15h10l1-15M10 10v7m4-7v7",
  settings: "M3 6h6m4 0h8M3 17h10m4 0h4M9 3v6h4V3zM13 14v6h4v-6z",
  download: "M12 3v12m-5-5 5 5 5-5M4 16v5h16v-5",
  play: "M6 4v16l13-8z",
  note: "M9 17V6l11-3v11M9 17a3 3 0 1 1-3-3h3m11 0a3 3 0 1 1-3-3h3",
};
for (const el of document.querySelectorAll("[data-icon]")) {
  el.insertAdjacentHTML(
    "afterbegin",
    '<svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="' +
      icons[el.dataset.icon] +
      '"/></svg>',
  );
}
let queue = [],
  active,
  running,
  busy = false,
  cancelled = false,
  entries = [],
  timer;
const selected = () => queue.filter((t) => t.selected);
const seen = (t) => entries.some((row) => row.video_id === t.id);
function notify(message) {
  clearTimeout(timer);
  $("toast").hidden = false;
  $("toast").textContent = String(message);
  timer = setTimeout(() => ($("toast").hidden = true), 6500);
}
window.onunhandledrejection = (e) => notify(e.reason);
function quality() {
  const f = $("format").value;
  const values =
    f === "MP3"
      ? [320, 256, 192, 128]
      : f === "MP4"
        ? [0, 2160, 1440, 1080, 720, 480, 360]
        : [0];
  $("quality").replaceChildren(
    ...values.map(
      (v) =>
        new Option(
          v
            ? v + (f === "MP3" ? " kbps" : "p")
            : f === "MP4"
              ? "สูงสุด"
              : "24-bit",
          v,
        ),
    ),
  );
  if (values.includes(Number(localStorage[f])))
    $("quality").value = localStorage[f];
  $("quality").disabled = busy || values.length === 1;
  $("tags").disabled = busy || f !== "MP3";
}
function volume() {
  const v = $("level").value;
  $("custom").hidden = v !== "custom";
  $("value").textContent = $("slider").value + " LUFS";
  $("hint").textContent =
    v === "off"
      ? "คงระดับเสียงเดิมของทุกเพลงที่เลือก"
      : v === "headroom"
        ? "ลดเสียงทั้งเพลงเฉพาะเมื่อพีคเกิน −1 dBTP ก่อนเข้ารหัส"
        : "วัดแยกทุกเพลงที่เลือก จำกัดเกนตามพีค −1 dBTP จึงอาจเบากว่าเป้าหมาย";
}
$("slider").oninput = $("level").onchange = volume;
$("format").onchange = () => {
  localStorage.format = $("format").value;
  quality();
};
$("quality").onchange = () =>
  (localStorage[$("format").value] = $("quality").value);
if (["MP3", "MP4", "FLAC", "WAV"].includes(localStorage.format))
  $("format").value = localStorage.format;
for (const key of ["tags", "jpg"]) {
  $(key).checked = localStorage[key] !== "false";
  $(key).onchange = () => (localStorage[key] = $(key).checked);
}
function controls() {
  const n = selected().length;
  document.querySelectorAll(".lock").forEach((el) => (el.disabled = busy));
  $("quality").disabled = busy || $("quality").length === 1;
  $("tags").disabled = busy || $("format").value !== "MP3";
  $("all").checked = n > 0 && n === queue.length;
  $("all").indeterminate = n > 0 && n < queue.length;
  $("all").disabled = busy || !queue.length;
  $("count").textContent = queue.length;
  $("remove").disabled = busy || !n;
  $("download").lastChild.textContent = "ดาวน์โหลด (" + n + ")";
  $("download").hidden = busy;
  $("download").disabled = !n;
  $("cancel").hidden = !busy;
  $("preview").disabled = busy || !active;
  $("play").disabled = busy || !active?.path;
  $("empty").hidden = !!queue.length;
}
function render() {
  $("list").replaceChildren();
  for (const t of queue) {
    const row = document.createElement("div");
    row.className = "row track" + (active === t ? " active" : "");
    row.innerHTML =
      '<input type="checkbox"><img alt=""><div class="grow"><button class="plain truncate"></button><small></small></div><span class="truncate"></span>';
    const box = row.querySelector("input"),
      title = row.querySelector("button");
    box.checked = t.selected;
    box.disabled = busy;
    box.setAttribute("aria-label", t.title);
    box.onchange = () => {
      t.selected = box.checked;
      controls();
    };
    row.querySelector("img").src =
      "https://i.ytimg.com/vi/" + t.id + "/mqdefault.jpg";
    title.textContent = title.title = t.title;
    title.onclick = () => invoke("open_location", { id: t.id });
    row.onclick = (e) => {
      if (e.target !== box && e.target !== title) {
        active = t;
        render();
      }
    };
    const time = t.duration
      ? Math.floor(t.duration / 60) +
        ":" +
        String(Math.floor(t.duration % 60)).padStart(2, "0")
      : "";
    row.querySelector("small").textContent = [
      time,
      seen(t) ? "เคยโหลดแล้ว" : "",
    ]
      .filter(Boolean)
      .join(" · ");
    t.label = row.querySelector("span");
    status(t, t.status);
    $("list").append(row);
  }
  controls();
}
function status(t, message) {
  t.status = message;
  t.label.title = t.label.textContent = message;
}
function videoId(s) {
  try {
    const url = new URL(s),
      host = url.hostname,
      parts = url.pathname.split("/");
    if (!["http:", "https:"].includes(url.protocol)) return;
    const id =
      host === "youtu.be"
        ? parts[1]
        : /(^|\.)youtube\.com$/.test(host)
          ? ["shorts", "live", "embed"].includes(parts[1])
            ? parts[2]
            : url.searchParams.get("v")
          : null;
    if (id && /^[\w-]{11}$/.test(id)) return id;
  } catch {}
}
async function batch(items, action, options) {
  if (busy) return;
  cancelled = false;
  busy = true;
  render();
  try {
    await invoke("stop", { cancel: false });
    for (const t of items) {
      if (cancelled) break;
      running = t;
      const previous = t.status;
      status(
        t,
        {
          info: "อ่านข้อมูล…",
          preview: "เตรียมตัวอย่าง…",
          download: "กำลังโหลด…",
        }[action],
      );
      try {
        const data = await invoke("process", { id: t.id, action, options });
        if (action === "preview") {
          status(t, previous);
          await play(t, data.path, "ตัวอย่าง 30 วินาที");
        }
        if (action === "info") {
          t.title = data.title || t.id;
          t.duration = data.duration;
          status(t, "พร้อม");
        }
        if (action === "download") {
          t.title = data.title;
          t.path = data.path;
          entries.push(data);
          status(
            t,
            "สำเร็จ" +
              (data.target || options.level === "headroom"
                ? " · " + data.gain.toFixed(1) + " dB"
                : "") +
              (data.warning ? " · " + data.warning : ""),
          );
          if (data.warning) notify(data.warning);
        }
      } catch (e) {
        status(t, String(e));
        if (!cancelled) notify(e);
      }
      render();
    }
  } finally {
    running = null;
    busy = false;
    render();
  }
}
window.__TAURI__.event.listen("progress", (e) => {
  if (running) status(running, e.payload);
});
$("cancel").onclick = () => {
  cancelled = true;
  return invoke("stop", { cancel: true });
};
$("all").onchange = () => {
  queue.forEach((t) => (t.selected = $("all").checked));
  render();
};
$("remove").onclick = () => {
  queue = queue.filter((t) => !t.selected);
  if (!queue.includes(active)) active = queue[0];
  render();
};
$("add").onclick = () => {
  const items = [];
  let invalid = 0;
  for (const s of $("links").value.trim().split(/\s+/)) {
    const id = videoId(s);
    if (!id) {
      invalid++;
      continue;
    }
    if (queue.some((t) => t.id === id)) continue;
    const t = { id, title: id, selected: true, status: "รออ่านข้อมูล" };
    items.push(t);
    queue.push(t);
  }
  if (!items.length)
    return notify("กรุณาใส่ลิงก์วิดีโอ YouTube ที่ไม่ซ้ำในคิว");
  if (invalid) notify("ข้ามลิงก์ที่ไม่ถูกต้อง " + invalid + " รายการ");
  $("links").value = "";
  active ??= items[0];
  return batch(items, "info");
};
document.ondragover = (e) => e.preventDefault();
document.ondrop = (e) => {
  e.preventDefault();
  $("links").value =
    e.dataTransfer.getData("text/plain") ||
    e.dataTransfer.getData("text/uri-list");
};
$("download").onclick = async () => {
  const items = selected();
  const options = {
    format: $("format").value.toLowerCase(),
    quality: Number($("quality").value),
    level:
      $("level").value === "custom"
        ? { custom: Number($("slider").value) }
        : $("level").value,
    tags: $("tags").checked,
    jpg: $("jpg").checked,
  };
  if (
    items.some(seen) &&
    !(await confirmAction("มีรายการที่เคยดาวน์โหลดแล้ว ต้องการโหลดซ้ำหรือไม่"))
  )
    return;
  return batch(items, "download", options);
};
async function play(t, path, subtitle) {
  $("playing").textContent = t.title;
  $("subtitle").textContent = subtitle;
  $("audio").src = convertFileSrc(path);
  await $("audio").play();
}
$("preview").onclick = () => batch([active], "preview");
$("play").onclick = () => play(active, active.path, "ไฟล์ที่ดาวน์โหลดแล้ว");
$("open").onclick = () => invoke("open_location");
async function config() {
  const data = await invoke("config");
  entries = data.entries;
  $("path").textContent = $("path").title = data.paths.folder;
  $("logpath").textContent = data.paths.history;
  if (data.error) notify(data.error);
  $("records").replaceChildren();
  for (const row of [...entries].reverse()) {
    const el = document.createElement("div");
    el.textContent = row.title;
    const detail = document.createElement("small");
    detail.textContent =
      new Date(row.downloaded_at).toLocaleString("th-TH") + " · " + row.path;
    el.append(detail);
    $("records").append(el);
  }
  if (!entries.length) $("records").textContent = "ยังไม่มีประวัติ";
  render();
}
$("history").onclick = async () => {
  await config();
  $("log").showModal();
};
$("close").onclick = () => $("log").close();
$("clear").onclick = async () => {
  if (
    await confirmAction("ล้างประวัติทั้งหมด โดยเก็บไฟล์ที่ดาวน์โหลดไว้หรือไม่")
  ) {
    await invoke("clear_history");
    await config();
  }
};
for (const key of ["folder", "move"])
  $(key).onclick = async () => {
    await invoke("choose", { history: key === "move" });
    await config();
  };
function collapseSettings(collapsed) {
  $("settings").hidden = collapsed;
  $("expand").hidden = $("compact").hidden = !collapsed;
  $(collapsed ? "compact" : "settings").append($("actions"));
  const level = $("level").value === "custom"
    ? $("value").textContent
    : $("level").selectedOptions[0].textContent;
  $("summary").textContent = [
    $("format").value,
    $("quality").selectedOptions[0].textContent,
    level,
  ].join("  ·  ");
  localStorage.collapsed = String(collapsed);
}
$("collapse").onclick = () => collapseSettings(true);
$("expand").onclick = () => collapseSettings(false);
quality();
volume();
collapseSettings(localStorage.collapsed === "true");
render();
config();
