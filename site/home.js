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
    document.title = en ? "EvoHime — AI assistant for Windows" : russian.title;
    description.content = en ? "Work with code and tasks on Windows using local or cloud models, chats and project memory." : russian.description;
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
      const value = read(await response.json());
      if (typeof value !== "string" || !Number.isFinite(Date.parse(value))) return;
      document.getElementById(id).dateTime = value;
      formatDates();
    } catch { /* Dates are optional. */ }
  }

  const api = "https://api.github.com/repos/rkfsociety/EvoHime/";
  dateFor("installer", api + "releases/tags/installer", release =>
    release.assets.find(asset => asset.name === "EvoHime-Setup.exe")?.updated_at);
  dateFor("main", api + "commits/main", data => data.commit.committer.date);
  dateFor("snapshot", "development/records.json", data => data.updated);
})();
