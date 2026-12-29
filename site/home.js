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
    description.content = en ? "A personal AI assistant for Windows and Android: conversation, memory, projects, scheduled tasks and Hive agents." : russian.description;
    document.querySelector(".desktop-nav").setAttribute("aria-label", en ? "Navigation" : "Навигация");
    document.querySelector(".mobile-nav summary").setAttribute("aria-label", en ? "Menu" : "Меню");
    document.querySelector(".mobile-nav nav").setAttribute("aria-label", en ? "Menu" : "Меню");
    document.querySelector(".languages").setAttribute("aria-label", en ? "Language" : "Язык");
    document.querySelector(".app-window").setAttribute("aria-label", en ? "Illustrative EvoHime interface" : "Пример интерфейса EvoHime");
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

  // Use the development snapshot date without repeating technical records on the homepage.
  dateFor("snapshot", "development/records.json", data => data.updated);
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
