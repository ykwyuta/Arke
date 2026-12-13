"use strict";
const $ = (s) => document.querySelector(s);
const el = (tag, text, cls) => {
  const n = document.createElement(tag);
  if (text !== undefined) n.textContent = text;
  if (cls) n.className = cls;
  return n;
};
const join = (a, b) => `${a.replace(/\/$/, "")}/${b}`;
const parent = (p) => p.replace(/\/[^/]+\/?$/, "") || "/";
const bytes = (n) => {
  if (n < 1024) return `${n} B`;
  const u = ["KB", "MB", "GB", "TB"];
  let i = -1;
  do {
    n /= 1024;
    i++;
  } while (n >= 1024 && i < 3);
  return `${n.toFixed(1)} ${u[i]}`;
};
let tabs = [],
  current = 0,
  active = 0,
  clipboard = null,
  bookmarks = [],
  shownJobs = new Set();
const state = () => tabs[current];
const pane = () => state().panes[active];
const fresh = (path) => ({
  path,
  entries: [],
  selected: new Set(),
  history: [path],
  index: 0,
  query: "",
  recursive: false,
  sort: "name",
  descending: false,
  request: 0,
});
const makeButton = (text, fn, title) => {
  const b = el("button", text);
  b.onclick = fn;
  if (title) b.title = title;
  return b;
};
function notify(message) {
  $("#toast").textContent = message;
  $("#toast").hidden = false;
  clearTimeout(notify.timer);
  notify.timer = setTimeout(() => ($("#toast").hidden = true), 6500);
}
async function api(url, data) {
  const r = await fetch(
    url,
    data === undefined
      ? {}
      : {
          method: "POST",
          headers: {
            "Content-Type": "application/json",
            "X-Arke-Request": "1",
          },
          body: JSON.stringify(data),
        },
  );
  const body = await r.json();
  if (!r.ok) throw Error(body.error || r.statusText);
  return body;
}
function safe(fn) {
  return (...args) =>
    Promise.resolve()
      .then(() => fn(...args))
      .catch((e) => notify(e.message));
}
function save() {
  try {
    localStorage.setItem(
      "arke-web",
      JSON.stringify({
        tabs: tabs.map((t) => ({
          paths: t.panes.map((p) => p.path),
          split: t.split,
          grid: t.grid,
        })),
        current,
        bookmarks,
        dark: document.body.classList.contains("dark"),
      }),
    );
  } catch {}
}
function status() {
  const p = pane();
  $("#status").textContent =
    `${p.entries.length.toLocaleString()} 項目 · ${p.selected.size} 選択${p.truncated ? " · 検索上限に達しました。範囲を絞ってください" : ""}`;
  for (const id of ["copy", "cut", "delete", "download", "properties"])
    $(`#${id}`).disabled = !p.selected.size;
  $("#rename").disabled = p.selected.size !== 1;
  $("#paste").disabled = !clipboard;
}
function renderTabs() {
  const nav = $("#tabs");
  nav.replaceChildren();
  tabs.forEach((t, i) => {
    const wrap = el("div", undefined, `tab ${i === current ? "active" : ""}`);
    const b = makeButton(t.panes[0].path.split("/").pop() || "ホーム", () => {
      current = i;
      active = 0;
      render();
      refresh();
    });
    b.setAttribute("aria-current", String(i === current));
    wrap.append(b);
    if (tabs.length > 1)
      wrap.append(
        makeButton(
          "×",
          () => {
            tabs.splice(i, 1);
            current = Math.min(current, tabs.length - 1);
            active = 0;
            render();
            refresh();
          },
          "タブを閉じる",
        ),
      );
    nav.append(wrap);
  });
}
function renderBookmarks() {
  const nav = $("#bookmarks");
  nav.replaceChildren();
  bookmarks.forEach((path) => {
    const row = el("div", undefined, "bookmark-row");
    row.append(
      makeButton(
        `◇ ${path.split("/").pop() || "ホーム"}`,
        safe(() => navigate(pane(), path)),
        path,
      ),
      makeButton(
        "×",
        () => {
          bookmarks = bookmarks.filter((p) => p !== path);
          renderBookmarks();
          save();
        },
        "削除",
      ),
    );
    nav.append(row);
  });
}
function render() {
  renderTabs();
  $("#split").setAttribute("aria-pressed", String(state().split));
  $("#panes").replaceChildren();
  state()
    .panes.slice(0, state().split ? 2 : 1)
    .forEach((p, i) => {
      const section = el(
        "section",
        undefined,
        `pane ${active === i ? "active" : ""}`,
      );
      section.dataset.index = i;
      section.setAttribute("aria-label", i ? "右ペイン" : "左ペイン");
      p.section = section;
      section.addEventListener("pointerdown", () => {
        active = i;
        document
          .querySelectorAll(".pane")
          .forEach((n, j) => n.classList.toggle("active", i === j));
        status();
      });
      const address = el("form", undefined, "address");
      const path = el("input");
      path.value = p.path;
      path.setAttribute("aria-label", "フォルダーのパス");
      const back = makeButton(
        "←",
        safe(() => history(p, -1)),
        "戻る Alt+←",
      );
      back.disabled = p.index === 0;
      const forward = makeButton(
        "→",
        safe(() => history(p, 1)),
        "進む Alt+→",
      );
      forward.disabled = p.index === p.history.length - 1;
      address.append(
        back,
        forward,
        makeButton(
          "↑",
          safe(() => navigate(p, parent(p.path))),
          "親フォルダー",
        ),
        path,
        makeButton(
          "↻",
          safe(() => load(p)),
          "更新",
        ),
      );
      address.querySelectorAll("button").forEach((b) => (b.type = "button"));
      address.onsubmit = safe((e) => {
        e.preventDefault();
        return navigate(p, path.value);
      });
      const searchbar = el("div", undefined, "searchbar");
      const search = el("input");
      search.type = "search";
      search.placeholder = "名前で検索…（*.pdf）";
      search.setAttribute("aria-label", "ファイル検索");
      search.value = p.query;
      let timer;
      search.oninput = () => {
        p.query = search.value;
        clearTimeout(timer);
        timer = setTimeout(
          safe(() => load(p)),
          220,
        );
      };
      const label = el("label");
      const check = el("input");
      check.type = "checkbox";
      check.checked = p.recursive;
      check.onchange = safe(() => {
        p.recursive = check.checked;
        return load(p);
      });
      label.append(check, document.createTextNode(" サブフォルダーも検索"));
      searchbar.append(search, label);
      const contents = el("div", undefined, "contents");
      contents.tabIndex = 0;
      contents.setAttribute("aria-label", "ファイル一覧");
      contents.onclick = (e) => {
        if (e.target === contents) {
          p.selected.clear();
          draw(p);
        }
      };
      section.append(address, searchbar, contents);
      $("#panes").append(section);
      section.ondragover = (e) => {
        e.preventDefault();
        section.classList.add("drop");
      };
      section.ondragleave = () => section.classList.remove("drop");
      section.ondrop = safe(async (e) => {
        e.preventDefault();
        active = i;
        section.classList.remove("drop");
        await upload(e.dataTransfer.files, p);
      });
      draw(p);
    });
  status();
  save();
}
function draw(p) {
  if (!p.section?.isConnected) return;
  const contents = p.section.querySelector(".contents");
  contents.classList.toggle("grid", !!state().grid);
  contents.replaceChildren();
  const head = el("div", undefined, "file-head");
  head.append(el("span"));
  for (const [key, label, cls] of [
    ["name", "名前", ""],
    ["size", "サイズ", ""],
    ["type", "種類", "type"],
    ["modified", "更新日時", "date"],
  ]) {
    const b = makeButton(
      `${label}${p.sort === key ? (p.descending ? " ↓" : " ↑") : ""}`,
      () => {
        p.descending = p.sort === key ? !p.descending : false;
        p.sort = key;
        draw(p);
      },
    );
    b.className = cls;
    head.append(b);
  }
  contents.append(head);
  const entries = [...p.entries].sort((a, b) => {
    if (a.directory !== b.directory) return a.directory ? -1 : 1;
    const x = a[p.sort],
      y = b[p.sort];
    return (
      (typeof x === "number"
        ? x - y
        : x.localeCompare(y, undefined, { numeric: true })) *
      (p.descending ? -1 : 1)
    );
  });
  p.visible = entries;
  for (const item of entries) {
    const row = el(
      "button",
      undefined,
      `file ${p.selected.has(item.path) ? "selected" : ""}`,
    );
    row.setAttribute("aria-pressed", String(p.selected.has(item.path)));
    row.title = item.path;
    row.append(
      el("span", item.directory ? "▰" : "▤", "file-icon"),
      el("span", item.name, "name"),
      el("span", item.directory ? "—" : bytes(item.size), "meta"),
      el("span", item.type, "meta type"),
      el("span", new Date(item.modified * 1000).toLocaleString(), "meta date"),
    );
    row.onclick = (e) => {
      if (e.shiftKey && p.anchor) {
        const a = entries.findIndex((x) => x.path === p.anchor),
          b = entries.indexOf(item);
        p.selected = new Set(
          entries.slice(Math.min(a, b), Math.max(a, b) + 1).map((x) => x.path),
        );
      } else if (e.ctrlKey || e.metaKey) {
        p.selected.has(item.path)
          ? p.selected.delete(item.path)
          : p.selected.add(item.path);
        p.anchor = item.path;
      } else {
        p.selected = new Set([item.path]);
        p.anchor = item.path;
      }
      const focusIndex = entries.indexOf(item);
      draw(p);
      contents.querySelectorAll(".file")[focusIndex]?.focus();
      status();
    };
    row.ondblclick = safe(() =>
      item.directory ? navigate(p, item.path) : preview(item),
    );
    row.onkeydown = (e) => {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const i = Math.max(
          0,
          Math.min(
            entries.length - 1,
            entries.indexOf(item) + (e.key === "ArrowDown" ? 1 : -1),
          ),
        );
        p.selected = new Set([entries[i].path]);
        p.anchor = entries[i].path;
        draw(p);
        contents.querySelectorAll(".file")[i]?.focus();
        status();
      }
    };
    contents.append(row);
  }
  if (!entries.length)
    contents.append(
      el(
        "div",
        p.error ||
          (p.query
            ? "該当する項目がありません"
            : "フォルダーは空です。ファイルをドロップしてアップロードできます。"),
        "empty",
      ),
    );
}
async function load(p) {
  const request = ++p.request;
  try {
    const data = await api(
      `/api/list?${new URLSearchParams({ path: p.path, q: p.query, recursive: p.recursive ? "1" : "0", hidden: $("#hidden").checked ? "1" : "0" })}`,
    );
    if (request !== p.request) return;
    p.entries = data.entries;
    p.truncated = data.truncated;
    p.error = null;
    p.selected = new Set(
      [...p.selected].filter((s) => p.entries.some((e) => e.path === s)),
    );
    draw(p);
    status();
  } catch (e) {
    if (request !== p.request) return;
    p.error = e.message;
    p.entries = [];
    draw(p);
    notify(e.message);
  }
}
async function navigate(p, path) {
  const data = await api(
    `/api/list?${new URLSearchParams({ path, hidden: $("#hidden").checked ? "1" : "0" })}`,
  );
  p.request++;
  p.path = data.path;
  p.query = "";
  p.entries = data.entries;
  p.error = null;
  p.selected.clear();
  p.history = p.history.slice(0, p.index + 1);
  p.history.push(p.path);
  p.index++;
  render();
}
async function history(p, delta) {
  const index = p.index + delta;
  if (index < 0 || index >= p.history.length) return;
  p.index = index;
  p.path = p.history[index];
  p.query = "";
  p.selected.clear();
  render();
  await load(p);
}
function refresh() {
  return Promise.all(state().panes.map(load));
}
async function operation(data) {
  await api("/api/operations", data);
  await poll();
}
function selected() {
  return pane().entries.filter((e) => pane().selected.has(e.path));
}
async function preview(item) {
  if (!item) return;
  if (item.directory) return navigate(pane(), item.path);
  const body = $("#preview-body");
  body.replaceChildren(el("p", "読み込み中…"));
  $("#preview-title").textContent = item.name;
  if (!$("#preview").open) $("#preview").showModal();
  const url = `/api/preview?path=${encodeURIComponent(item.path)}`;
  const ext = item.name.split(".").pop().toLowerCase();
  let node;
  if (["png", "jpg", "jpeg", "gif", "webp", "bmp"].includes(ext)) {
    node = el("img");
    node.alt = item.name;
    node.src = url;
  } else if (
    ["mp4", "webm", "ogv", "mp3", "wav", "ogg", "m4a", "flac"].includes(ext)
  ) {
    node = el(
      ["mp3", "wav", "ogg", "m4a", "flac"].includes(ext) ? "audio" : "video",
    );
    node.controls = true;
    node.src = url;
  } else if (ext === "pdf") {
    node = el("iframe");
    node.title = item.name;
    node.src = url;
  } else {
    const r = await fetch(url);
    if (!r.ok) throw Error((await r.json()).error);
    if (!(r.headers.get("content-type") || "").includes("application/json")) {
      body.replaceChildren(
        el("p", "このファイルはダウンロードして開いてください。"),
      );
      return;
    }
    const data = await r.json();
    node = el(
      "pre",
      data.text + (data.truncated ? "\n\n…プレビューは1 MiBまでです" : ""),
    );
  }
  body.replaceChildren(node);
}
function showInfo(title, content) {
  $("#info-title").textContent = title;
  $("#info-body").replaceChildren(content);
  if (!$("#info").open) $("#info").showModal();
}
async function upload(files, p = pane()) {
  for (const file of files) {
    $("#status").textContent = `アップロード中: ${file.name}`;
    const r = await fetch(
      `/api/upload?path=${encodeURIComponent(join(p.path, file.name))}`,
      { method: "POST", headers: { "X-Arke-Request": "1" }, body: file },
    );
    if (!r.ok) throw Error((await r.json()).error);
  }
  await refresh();
  notify(`${files.length} 件のアップロードが完了しました`);
}
async function poll() {
  try {
    const { jobs } = await api("/api/jobs");
    const box = $("#jobs");
    box.replaceChildren();
    for (const job of jobs.slice(-8).reverse()) {
      const row = el("div", undefined, `job ${job.state}`);
      row.append(
        el(
          "span",
          {
            copy: "コピー",
            move: "移動",
            delete: "削除",
            restore: "復元",
            rename: "名前変更",
            mkdir: "フォルダー作成",
          }[job.action] || job.action,
        ),
        el(
          "span",
          { queued: "待機中", running: "処理中", done: "完了", failed: "失敗" }[
            job.state
          ],
        ),
      );
      if (job.error) row.append(el("span", job.error));
      if (job.result?.undo)
        row.append(
          makeButton(
            "元に戻す",
            safe(() =>
              operation({ action: "restore", token: job.result.undo }),
            ),
          ),
        );
      box.append(row);
      if (["done", "failed"].includes(job.state) && !shownJobs.has(job.id)) {
        shownJobs.add(job.id);
        if (job.error) notify(job.error);
        await refresh();
      }
    }
    $("#connection").textContent = "共有フォルダー";
  } catch {
    $("#connection").textContent = "接続を確認してください";
  }
}
$("#new-tab").onclick = () => {
  tabs.push({
    panes: [fresh(pane().path), fresh("/")],
    split: false,
    grid: false,
  });
  current = tabs.length - 1;
  active = 0;
  render();
  refresh();
};
$("#split").onclick = () => {
  state().split = !state().split;
  active = 0;
  render();
  refresh();
};
$("#view").onclick = () => {
  state().grid = !state().grid;
  render();
};
$("#hidden").onchange = safe(refresh);
$("#home").onclick = safe(() => navigate(pane(), "/"));
$("#bookmark").onclick = () => {
  if (!bookmarks.includes(pane().path)) bookmarks.push(pane().path);
  renderBookmarks();
  save();
};
$("#theme").onclick = () => {
  document.body.classList.toggle("dark");
  save();
};
$("#mkdir").onclick = safe(() => {
  const name = prompt("新しいフォルダー名");
  if (name) {
    if (name === "." || name === ".." || /[\\/]/.test(name))
      throw Error("単一のフォルダー名を入力してください");
    return operation({ action: "mkdir", target: join(pane().path, name) });
  }
});
$("#upload").onclick = () => $("#upload-input").click();
$("#upload-input").onchange = safe(async (e) => {
  try {
    await upload(e.target.files);
  } finally {
    e.target.value = "";
  }
});
$("#copy").onclick = () => {
  clipboard = { paths: [...pane().selected], action: "copy" };
  status();
  notify("コピーしました。貼り付け先を開いてください。");
};
$("#cut").onclick = () => {
  clipboard = { paths: [...pane().selected], action: "move" };
  status();
  notify("移動先を開いて貼り付けてください。");
};
$("#paste").onclick = safe(async () => {
  if (!clipboard) return;
  const data = clipboard;
  await operation({ ...data, destination: pane().path });
  if (data.action === "move") clipboard = null;
  status();
});
$("#rename").onclick = safe(() => {
  const item = selected()[0];
  if (!item) return;
  const name = prompt("新しい名前", item.name);
  if (name && name !== item.name)
    return operation({ action: "rename", path: item.path, name });
});
$("#delete").onclick = safe(() => {
  const paths = [...pane().selected];
  if (paths.length && confirm(`${paths.length} 件をごみ箱へ移動しますか？`))
    return operation({ action: "delete", paths });
});
$("#download").onclick = () => {
  for (const item of selected()) {
    const a = el("a");
    a.href = `/api/${item.directory ? "archive" : "file"}?path=${encodeURIComponent(item.path)}`;
    a.download = item.name + (item.directory ? ".zip" : "");
    document.body.append(a);
    a.click();
    a.remove();
  }
};
$("#properties").onclick = () => {
  const items = selected();
  const box = el("div");
  for (const item of items) {
    const p = el("p");
    p.append(
      el("strong", item.name),
      el("div", item.path),
      el(
        "div",
        `${item.type} · ${item.directory ? "フォルダー" : bytes(item.size)} · ${new Date(item.modified * 1000).toLocaleString()}`,
      ),
    );
    box.append(p);
  }
  showInfo("項目の情報", box);
};
$("#trash").onclick = safe(async () => {
  const { entries } = await api("/api/trash");
  const box = el("div");
  if (!entries.length) box.append(el("p", "ごみ箱は空です。"));
  for (const entry of entries) {
    const row = el("p");
    row.append(
      el("span", entry.items.map((i) => i.path).join("、")),
      makeButton(
        "復元",
        safe(async () => {
          await operation({ action: "restore", token: entry.token });
          $("#info").close();
        }),
      ),
    );
    box.append(row);
  }
  showInfo("ごみ箱", box);
});
$("#help").onclick = () =>
  showInfo(
    "キーボード操作",
    el(
      "p",
      "Enter: 開く / Space: プレビュー / F2: 名前変更 / Delete: ごみ箱 / Ctrl・⌘+A: 全選択 / Ctrl・⌘+C, X, V: コピー・切り取り・貼り付け / Alt+←・→: 戻る・進む / Alt+↑: 親フォルダー / 矢印キー: 選択 / Ctrl・⌘+クリック: 複数選択 / Shift+クリック: 範囲選択",
    ),
  );
$("#preview-close").onclick = () => $("#preview").close();
$("#preview").addEventListener("close", () =>
  $("#preview-body").replaceChildren(),
);
$("#info-close").onclick = () => $("#info").close();
document.addEventListener(
  "keydown",
  safe((e) => {
    if (
      document.querySelector("dialog[open]") ||
      /INPUT|TEXTAREA|SELECT/.test(e.target.tagName)
    )
      return;
    const mod = e.ctrlKey || e.metaKey;
    let id;
    if (mod && ["a", "c", "x", "v"].includes(e.key.toLowerCase())) {
      e.preventDefault();
      if (e.key.toLowerCase() === "a") {
        pane().selected = new Set(pane().entries.map((i) => i.path));
        draw(pane());
        status();
        return;
      }
      id = { c: "copy", x: "cut", v: "paste" }[e.key.toLowerCase()];
    } else if (e.key === "F2") id = "rename";
    else if (e.key === "Delete") id = "delete";
    else if (e.key === " ") {
      e.preventDefault();
      return preview(selected()[0]);
    } else if (e.key === "Enter" && e.target.classList.contains("file")) {
      e.preventDefault();
      return preview(selected()[0]);
    } else if (e.altKey && e.key === "ArrowLeft") {
      e.preventDefault();
      return history(pane(), -1);
    } else if (e.altKey && e.key === "ArrowRight") {
      e.preventDefault();
      return history(pane(), 1);
    } else if (e.altKey && e.key === "ArrowUp") {
      e.preventDefault();
      return navigate(pane(), parent(pane().path));
    }
    if (id) {
      e.preventDefault();
      if (!$(`#${id}`).disabled) $(`#${id}`).click();
    }
  }),
);
try {
  const stored = JSON.parse(localStorage.getItem("arke-web"));
  if (stored) {
    tabs = stored.tabs.map((t) => ({
      panes: t.paths.map(fresh),
      split: t.split,
      grid: t.grid,
    }));
    current = Math.min(stored.current, tabs.length - 1);
    bookmarks = stored.bookmarks || [];
    document.body.classList.toggle("dark", !!stored.dark);
  }
} catch {}
if (!tabs.length) {
  tabs = [{ panes: [fresh("/"), fresh("/")], split: false, grid: false }];
  current = 0;
}
renderBookmarks();
render();
refresh();
poll();
setInterval(poll, 1200);
