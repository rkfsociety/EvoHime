(() => {
  const key = "evohime-dev-language";
  const root = document.documentElement;
  const buttons = document.querySelectorAll("[data-lang]");
  const description = document.querySelector('meta[name="description"]');
  const russian = { title: document.title, description: description.content };

  function formatDates() {
    const formatter = new Intl.DateTimeFormat(root.lang, {
      day: "numeric", month: "short", year: "numeric", timeZone: "UTC"
    });
    for (const node of document.querySelectorAll(".activity time[datetime]")) {
      node.textContent = " · " + formatter.format(new Date(node.dateTime));
    }
  }

  function select(lang) {
    const en = lang === "en";
    root.lang = en ? "en" : "ru";
    document.title = en ? "EvoHime — AI assistant for Windows and Android" : russian.title;
    description.content = en ? "A personal AI assistant for Windows and Android: chats, projects, tasks, agents and GitHub." : russian.description;
    document.querySelector("nav").setAttribute("aria-label", en ? "Navigation" : "Навигация");
    buttons.forEach(button => button.setAttribute("aria-pressed", String(button.dataset.lang === root.lang)));
    formatDates();
  }

  buttons.forEach(button => button.addEventListener("click", () => {
    select(button.dataset.lang);
    try { localStorage.setItem(key, root.lang); } catch {}
  }));
  window.addEventListener("pageshow", () => {
    try { select(localStorage.getItem(key)); } catch {}
  });

  // Keep the permanent links usable even when GitHub is rate limited.
  async function dateFor(id, url, read) {
    try {
      const response = await fetch(url, { cache: "no-cache" });
      if (!response.ok) return;
      const value = await read(await response.json());
      if (typeof value !== "string" || !Number.isFinite(Date.parse(value))) return;
      document.getElementById(id).dateTime = value;
      formatDates();
    } catch { /* Dates are optional. */ }
  }

  const api = "https://api.github.com/repos/rkfsociety/EvoHime/";
  dateFor("installer", api + "releases/latest", release =>
    /^installer-v\d+\.\d+\.\d+$/.test(release.tag_name) &&
      !release.draft && !release.prerelease &&
      release.assets?.some(asset => asset.name === "EvoHime-Setup.exe")
      ? release.published_at : null);
  dateFor("main", api + "commits/main", data => data.commit.committer.date);
  dateFor("apk", api + "releases/tags/android-latest", async release => {
    if (release.tag_name !== "android-latest" || release.draft || release.prerelease) return null;
    const apk = release.assets?.find(asset => asset.name === "EvoHime-Android.apk" && asset.state === "uploaded");
    const manifest = release.assets?.find(asset => asset.name === "latest.json" && asset.state === "uploaded");
    if (!apk) return null;
    if (apk.digest && manifest?.digest) {
      try {
        const response = await fetch(api + "releases?per_page=100", { cache: "no-cache" });
        if (response.ok) {
          const releases = await response.json();
          const matching = releases.filter(candidate => !candidate.draft && !candidate.prerelease && /^android-v\d+\.\d+\.\d+$/.test(candidate.tag_name) && [apk, manifest].every(stable => candidate.assets?.some(asset => asset.name === stable.name && asset.state === "uploaded" && asset.size === stable.size && asset.digest === stable.digest)));
          if (matching.length === 1) document.getElementById("apk-version").textContent = matching[0].tag_name.slice("android-v".length);
        }
      } catch { /* The APK link/date remain usable without a version. */ }
    }
    return apk.updated_at;
  });

  // Use the dashboard snapshot for both languages and all statuses.
  dateFor("snapshot", "development/records.json", data => {
    const labels = {
      progress: ["В работе", "In progress"],
      partial: ["Частично готово", "Partially implemented"],
      planned: ["В планах", "Planned"]
    };
    function pair(parent, tag, ru, en) {
      const node = document.createElement(tag);
      for (const [lang, text] of [["ru", ru], ["en", en]]) {
        const part = document.createElement("bdi");
        part.lang = lang;
        part.textContent = text;
        node.append(part);
      }
      parent.append(node);
      return node;
    }
    const grid = document.getElementById("directions");
    for (const id of ["193", "210", "211"]) {
      const item = data.items.find(entry => entry.id === id);
      if (!item || !Object.hasOwn(labels, item.status)) continue;
      const card = document.createElement("article");
      card.className = "card";
      pair(card, "span", ...labels[item.status]).className = "card-tag";
      pair(card, "h3", item.title.ru, item.title.en);
      pair(card, "p", item.summary.ru, item.summary.en);
      grid.append(card);
    }
    document.getElementById("roadmap").hidden = !grid.childElementCount;
    return data.updated;
  });
})();

document.querySelectorAll(".mobile-nav").forEach(menu => {
  menu.querySelectorAll("a").forEach(link => link.addEventListener("click", () => { menu.open = false; }));
  menu.addEventListener("keydown", event => {
    if (event.key === "Escape") {
      menu.open = false;
      menu.querySelector("summary").focus();
    }
  });
});
