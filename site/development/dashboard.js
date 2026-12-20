(() => {
  "use strict";
  const words = {
    ru: {
      eyebrow: "EVOHIME / РАЗВИТИЕ", heading: "Развитие проекта",
      intro: "Дорожная карта, результаты анализов и состояние направлений разработки Евы.",
      updated: "Снимок данных", all: "Все записи", roadmap: "Дорожная карта", analysis: "Анализы", decision: "Решения", accepted: "Принято",
      search: "Поиск по записям", placeholder: "Название, номер или описание", filter: "Статус",
      any: "Все статусы", done: "Завершено", progress: "В работе", planned: "Запланировано",
      partial: "Частичный анализ", total: "Направлений", reports: "Анализов",
      source: "Исходный документ ↗", empty: "По заданным условиям записей нет.",
      error: "Не удалось загрузить данные. Обновите страницу позже.",
      note: "Статусы отражают снимок документов проекта. Записи обновляются через GitHub и публикуются автоматически. Сырые журналы здесь не хранятся.",
      edit: "Обновить записи на GitHub ↗", plans: "Каталог планов ↗", id: "Запись"
    },
    en: {
      eyebrow: "EVOHIME / DEVELOPMENT", heading: "Project development",
      intro: "EvoHime's roadmap, analysis results and development status.",
      updated: "Data snapshot", all: "All entries", roadmap: "Roadmap", analysis: "Analyses", decision: "Decisions", accepted: "Accepted",
      search: "Search entries", placeholder: "Title, number or description", filter: "Status",
      any: "All statuses", done: "Completed", progress: "In progress", planned: "Planned",
      partial: "Partial analysis", total: "Directions", reports: "Analyses",
      source: "Source document ↗", empty: "No entries match these filters.",
      error: "Could not load data. Please refresh later.",
      note: "Statuses reflect a snapshot of project documents. Entries are updated on GitHub and published automatically. Raw logs are not stored here.",
      edit: "Update entries on GitHub ↗", plans: "Plan catalog ↗", id: "Entry"
    }
  };
  const byId = id => document.getElementById(id);
  let lang = "ru", tab = "all", records = [], updated = "", failed = false;
  try { if (localStorage.getItem("evohime-dev-language") === "en") lang = "en"; } catch (_) {}
  const el = (tag, className, value) => {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (value !== undefined) node.textContent = value;
    return node;
  };
  function render() {
    const t = words[lang];
    document.documentElement.lang = lang;
    const en = lang === "en";
    document.querySelector(".languages").setAttribute("aria-label", en ? "Language" : "Язык");
    byId("stats").setAttribute("aria-label", en ? "Overview" : "Обзор");
    document.querySelector(".tabs").setAttribute("aria-label", en ? "Sections" : "Разделы");
    document.title = "EvoHime — " + t.heading;
    document.querySelectorAll("[data-i18n]").forEach(node => { node.textContent = t[node.dataset.i18n]; });
    document.querySelectorAll("[data-lang]").forEach(node => node.setAttribute("aria-pressed", String(node.dataset.lang === lang)));
    document.querySelectorAll("[data-tab]").forEach(node => node.setAttribute("aria-pressed", String(node.dataset.tab === tab)));
    byId("search").placeholder = t.placeholder;
    byId("updated").textContent = updated ? t.updated + " · " + updated : "";
    const status = byId("status"), selected = status.value || "any";
    status.replaceChildren();
    ["any", "done", "progress", "planned", "partial", "accepted"].forEach(key => {
      const option = el("option", "", t[key]);
      option.value = key;
      status.append(option);
    });
    status.value = selected;
    const roadmap = records.filter(r => r.kind === "roadmap");
    const metrics = [
      [roadmap.length, t.total],
      [roadmap.filter(r => r.status === "done").length, t.done],
      [roadmap.filter(r => r.status === "progress").length, t.progress],
      [roadmap.filter(r => r.status === "planned").length, t.planned],
      [records.filter(r => r.kind === "analysis").length, t.reports]
    ];
    byId("stats").replaceChildren(...metrics.map(([count, label]) => {
      const stat = el("div", "stat");
      stat.append(el("strong", "", count), el("span", "", label));
      return stat;
    }));
    renderCards();
  }
  function renderCards() {
    const t = words[lang], query = byId("search").value.trim().toLocaleLowerCase();
    const status = byId("status").value;
    const filtered = records.filter(r =>
      (tab === "all" || r.kind === tab) && (status === "any" || r.status === status) &&
      [r.id, r.title[lang], r.summary[lang]].join(" ").toLocaleLowerCase().includes(query)
    );
    byId("message").textContent = failed ? t.error : filtered.length ? "" : t.empty;
    byId("cards").replaceChildren(...filtered.map(r => {
      const card = el("article", "card"), meta = el("div", "card-meta");
      meta.append(el("span", "", t[r.kind]), el("span", "badge " + r.status, t[r.status]));
      if (r.kind === "roadmap") meta.append(el("span", "", "#" + r.id));
      const link = el("a", "", t.source);
      link.href = r.source;
      card.append(meta, el("h2", "", r.title[lang]), el("p", "", r.summary[lang]), link);
      return card;
    }));
  }
  document.querySelectorAll("[data-lang]").forEach(node => node.addEventListener("click", () => {
    lang = node.dataset.lang;
    try { localStorage.setItem("evohime-dev-language", lang); } catch (_) {}
    render();
  }));
  document.querySelectorAll("[data-tab]").forEach(node => node.addEventListener("click", () => {
    tab = node.dataset.tab;
    byId("status").value = "any";
    render();
  }));
  byId("search").addEventListener("input", renderCards);
  byId("status").addEventListener("change", renderCards);
  render();
  window.addEventListener("pageshow", event => {
    if (!event.persisted) return;
    try { lang = localStorage.getItem("evohime-dev-language") === "en" ? "en" : "ru"; } catch {}
    render();
  });
  fetch("records.json", { cache: "no-cache" }).then(response => {
    if (!response.ok) throw new Error("Data unavailable");
    return response.json();
  }).then(data => {
    if (!Array.isArray(data.items) || !data.items.every(r =>
      ["roadmap", "analysis", "decision"].includes(r.kind) && ["done", "progress", "planned", "partial", "accepted"].includes(r.status) &&
      typeof r.id === "string" && typeof r.title?.ru === "string" && typeof r.title?.en === "string" &&
      typeof r.summary?.ru === "string" && typeof r.summary?.en === "string" &&
      typeof r.source === "string" && r.source.startsWith("https://github.com/rkfsociety/EvoHime/")
    )) throw new Error("Invalid data");
    records = data.items;
    updated = data.updated;
    render();
  }).catch(() => { failed = true; render(); });
})();
