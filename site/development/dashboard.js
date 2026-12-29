(() => {
  "use strict";
  const words = {
    ru: {
      heading: "Развитие Евы", intro: "Что уже реализовано, над чем идёт работа и что запланировано дальше.",
      updated: "Снимок данных", overview: "Состояние разработки", snapshotLabel: "По текущим направлениям",
      catalog: "Возможности и планы", all: "Всё", roadmap: "Дорожная карта", analysis: "Анализы",
      decision: "Достижения", accepted: "Принято", search: "Поиск", placeholder: "Название, номер или описание",
      filter: "Статус", sort: "Порядок", reset: "Сбросить", original: "По порядку", alphabetical: "По названию",
      any: "Все статусы", done: "Реализовано", progress: "В работе", planned: "В планах",
      partial: "Частично готово", total: "Активных направлений", reports: "Достижения",
      source: "Исходный документ ↗", empty: "По заданным условиям записей нет.",
      error: "Не удалось загрузить данные. Обновите страницу позже.", loading: "Загрузка записей…",
      count: "Найдено записей", note: "Здесь только актуальное развитие Евы. Технические подтверждения и история находятся в документации проекта.",
      edit: "Обновить записи ↗", plans: "Каталог планов ↗", home: "На главную"
    },
    en: {
      heading: "Eva development", intro: "What is implemented, what is in progress and what is planned next.",
      updated: "Data snapshot", overview: "Development status", snapshotLabel: "Current directions",
      catalog: "Capabilities and plans", all: "All", roadmap: "Roadmap", analysis: "Analyses",
      decision: "Achievements", accepted: "Accepted", search: "Search", placeholder: "Title, number or description",
      filter: "Status", sort: "Order", reset: "Reset", original: "Original order", alphabetical: "By title",
      any: "All statuses", done: "Implemented", progress: "In progress", planned: "Planned",
      partial: "Partially complete", total: "Active directions", reports: "Achievements",
      source: "Source document ↗", empty: "No entries match these filters.",
      error: "Could not load data. Please refresh later.", loading: "Loading entries…",
      count: "Entries found", note: "Only current Eva development is shown here. Technical evidence and history remain in the project documentation.",
      edit: "Update entries ↗", plans: "Plan catalog ↗", home: "Back to home"
    }
  };
  const byId = id => document.getElementById(id);
  const languageKey = "evohime-dev-language";
  let lang = "ru", tab = "decision", records = [], updated = "", state = "loading";
  try { if (localStorage.getItem(languageKey) === "en") lang = "en"; } catch {}
  const el = (tag, className, value) => {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (value !== undefined) node.textContent = value;
    return node;
  };
  function options(id, keys, selected) {
    const node = byId(id);
    node.replaceChildren(...keys.map(key => {
      const option = el("option", "", words[lang][key]);
      option.value = key;
      return option;
    }));
    node.value = selected;
  }
  function render() {
    const t = words[lang];
    document.documentElement.lang = lang;
    document.title = "EvoHime — " + t.heading;
    document.querySelectorAll("[data-i18n]").forEach(node => { node.textContent = t[node.dataset.i18n]; });
    document.querySelectorAll("[data-lang]").forEach(node => node.setAttribute("aria-pressed", String(node.dataset.lang === lang)));
    document.querySelectorAll("[data-tab]").forEach(node => node.setAttribute("aria-pressed", String(node.dataset.tab === tab)));
    document.querySelector(".desktop-nav").setAttribute("aria-label", lang === "ru" ? "Разделы" : "Sections");
    document.querySelector(".tabs").setAttribute("aria-label", lang === "ru" ? "Разделы" : "Sections");
    document.querySelector(".overview").setAttribute("aria-label", t.overview);
    document.querySelector(".languages").setAttribute("aria-label", lang === "ru" ? "Язык" : "Language");
    byId("search").placeholder = t.placeholder;
    const date = /^\d{4}-\d{2}-\d{2}$/.test(updated) ? new Intl.DateTimeFormat(lang, { dateStyle: "long", timeZone: "UTC" }).format(new Date(updated + "T12:00:00Z")) : "";
    byId("updated").textContent = date ? t.updated + " · " + date : "";
    options("status", ["any", "done", "progress", "planned", "partial", "accepted"], byId("status").value || "any");
    options("sort", ["original", "alphabetical"], byId("sort").value || "original");
    renderStats();
    renderCards();
    document.dispatchEvent(new CustomEvent("evohime-language", { detail: lang }));
  }
  function renderStats() {
    const t = words[lang], roadmap = records.filter(r => r.kind === "roadmap");
    const counts = Object.fromEntries(["done", "progress", "planned", "partial"].map(key => [key, roadmap.filter(r => r.status === key).length]));
    const achievements = records.filter(r => r.kind === "decision" && r.status === "done");
    const active = roadmap.filter(r => ["progress", "partial", "planned"].includes(r.status));
    const metrics = [
      [achievements.length, "done", "achievements"], [active.length, "total", "any"],
      [counts.progress + counts.partial, "progress", "progress"], [counts.planned, "planned", "planned"]
    ];
    byId("stats").replaceChildren(...metrics.map(([count, label, target]) => {
      const button = el("button", "stat");
      button.type = "button";
      button.dataset.tone = label;
      button.setAttribute("aria-pressed", String(target === "achievements" ? tab === "decision" && byId("status").value === "done" : tab === "roadmap" && byId("status").value === target));
      button.append(el("strong", "", count), el("span", "", label === "progress" ? t.progress + " / " + t.partial.toLowerCase() : t[label]));
      button.addEventListener("click", () => {
        tab = target === "achievements" ? "decision" : "roadmap";
        byId("status").value = target === "achievements" ? "done" : target;
        byId("search").value = "";
        render();
        document.querySelector("#catalog").scrollIntoView({ block: "start" });
      });
      return button;
    }));
    byId("distribution").replaceChildren(...Object.entries(counts).filter(([, n]) => n > 0).map(([key, n]) => {
      const segment = el("span", key);
      segment.style.flex = String(n);
      return segment;
    }));
  }
  function renderCards() {
    const t = words[lang], query = byId("search").value.trim().toLocaleLowerCase(lang);
    const status = byId("status").value, sort = byId("sort").value;
    const filtered = records.filter(r =>
      (tab === "all" || r.kind === tab) &&
      (status === "any" || r.status === status || (status === "progress" && r.status === "partial")) &&
      [r.id, r.title[lang], r.summary[lang]].join(" ").toLocaleLowerCase(lang).includes(query)
    );
    if (sort === "alphabetical") filtered.sort((a, b) => a.title[lang].localeCompare(b.title[lang], lang));
    byId("message").textContent = state === "error" ? t.error : state === "loading" ? t.loading : filtered.length ? t.count + " · " + filtered.length : t.empty;
    const nodes = [];
    const groups = status === "any" && sort === "original" && tab === "roadmap"
      ? ["progress", "partial", "planned", "done", "accepted"] : status === "any" && sort === "original" && tab === "all" ? ["decision", "roadmap"] : [null];
    for (const group of groups) {
      const entries = group ? filtered.filter(r => tab === "all" ? r.kind === group : r.status === group) : filtered;
      if (group && entries.length) nodes.push(el("h3", "group-title", t[group] + " · " + entries.length));
      for (const r of entries) {
        const card = el("article", "card"), meta = el("div", "card-meta");
        meta.append(el("span", "", t[r.kind]), el("span", "badge " + r.status, t[r.status]));
        if (r.kind === "roadmap") meta.append(el("span", "", "#" + r.id));
        const link = el("a", "", t.source);
        link.href = r.source;
        card.append(meta, el("h3", "", r.title[lang]), el("p", "", r.summary[lang]), link);
        nodes.push(card);
      }
    }
    byId("cards").replaceChildren(...nodes);
    renderStats();
  }
  document.querySelectorAll("[data-lang]").forEach(node => node.addEventListener("click", () => {
    lang = node.dataset.lang;
    try { localStorage.setItem(languageKey, lang); } catch {}
    render();
  }));
  document.querySelectorAll("[data-tab]").forEach(node => node.addEventListener("click", () => {
    tab = node.dataset.tab;
    byId("status").value = "any";
    render();
  }));
  byId("search").addEventListener("input", renderCards);
  for (const id of ["status", "sort"]) byId(id).addEventListener("change", renderCards);
  byId("reset").addEventListener("click", () => {
    tab = "decision";
    byId("search").value = "";
    byId("status").value = "any";
    byId("sort").value = "original";
    render();
  });
  window.addEventListener("pageshow", event => {
    if (!event.persisted) return;
    try { lang = localStorage.getItem(languageKey) === "en" ? "en" : "ru"; } catch {}
    render();
  });
  document.querySelectorAll(".mobile-nav").forEach(menu => {
    menu.querySelectorAll("a").forEach(link => link.addEventListener("click", () => { menu.open = false; }));
    menu.addEventListener("keydown", event => {
      if (event.key === "Escape") {
        menu.open = false;
        menu.querySelector("summary").focus();
      }
    });
  });
  render();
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
    records = data.items.filter(r => r.kind !== "analysis");
    updated = data.updated;
    state = "ready";
    render();
  }).catch(() => { state = "error"; render(); });
})();
