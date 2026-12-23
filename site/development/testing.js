(() => {
  "use strict";
  const byId = id => document.getElementById(id);
  const labels = {
    ru: {
      updateChecks: "Проверки обновлений", updateFailures: "Ошибки проверки обновлений",
      heading: "История тестирования", intro: "Опубликованные замеры и проблемы. Пустые значения означают отсутствие данных. Сравнивайте прогоны с одинаковыми условиями.",
      metric: "Показатель", runs: "Прогоны", issues: "История проблем", platform: "Платформа", version: "Версия", model: "Модель", provider: "Провайдер", component: "Компонент", all: "Все", unknown: "Нет данных",
      inputTokens: "Входящие токены", outputTokens: "Исходящие токены", totalTokens: "Всего токенов", cachedTokens: "Токены кеша", cacheHits: "Ответы из кеша", durationSeconds: "Время, с", modelRequests: "Запросы модели", toolCalls: "Вызовы инструментов", errors: "Ошибки", loops: "Зацикливания", recoveries: "Восстановления", completedTasks: "Завершённые задачи", failedTasks: "Неудачные задачи", activeAgents: "Агенты", core: "Core", agents: "Агенты", hive: "Улей", installer: "Установщик", updater: "Обновлятор", ui: "Интерфейс", before: "До", after: "После", no_changes: "Без изменений", success: "Успешно", failed: "Ошибка", partial: "Частично", open: "Открыта", resolved: "Устранена", source: "Источник ↗", phase: "Этап", comparison: "Изменение показателя", incompleteComparison: "Не оба прогона успешны: изменение показателя не доказывает улучшение качества или стоимости.", date: "Дата", outcome: "Результат", noData: "Нет замеров для выбранного показателя.", error: "Не удалось загрузить историю тестирования.", loading: "Загрузка истории…"
    },
    en: {
      updateChecks: "Update checks", updateFailures: "Update check failures",
      heading: "Testing history", intro: "Published measurements and issues. Empty values indicate missing data. Compare runs under matching conditions.",
      metric: "Metric", runs: "Runs", issues: "Issue history", platform: "Platform", version: "Version", model: "Model", provider: "Provider", component: "Component", all: "All", unknown: "Unknown",
      inputTokens: "Input tokens", outputTokens: "Output tokens", totalTokens: "Total tokens", cachedTokens: "Cached tokens", cacheHits: "Cache hits", durationSeconds: "Time, s", modelRequests: "Model requests", toolCalls: "Tool calls", errors: "Errors", loops: "Loops", recoveries: "Recoveries", completedTasks: "Completed tasks", failedTasks: "Failed tasks", activeAgents: "Agents", core: "Core", agents: "Agents", hive: "Hive", installer: "Installer", updater: "Updater", ui: "UI", before: "Before", after: "After", no_changes: "No changes", success: "Success", failed: "Failed", partial: "Partial", open: "Open", resolved: "Resolved", source: "Source ↗", phase: "Phase", comparison: "Metric change", incompleteComparison: "Not both runs succeeded: a metric change does not establish improved quality or cost.", date: "Date", outcome: "Outcome", noData: "No measurements for this metric.", error: "Could not load testing history.", loading: "Loading history…"
    }
  };
  const metrics = ["totalTokens", "inputTokens", "outputTokens", "cachedTokens", "cacheHits", "durationSeconds", "modelRequests", "toolCalls", "errors", "loops", "recoveries", "completedTasks", "failedTasks", "activeAgents", "updateChecks", "updateFailures"];
  const dimensions = ["platform", "version", "model", "provider", "component"];
  const filters = {};
  let data = null, metric = "totalTokens", failed = false;
  const language = () => document.documentElement.lang === "en" ? "en" : "ru";
  const make = (tag, text, className) => {
    const node = document.createElement(tag);
    if (text !== undefined) node.textContent = text;
    if (className) node.className = className;
    return node;
  };
  function option(value, text) {
    const node = make("option", text);
    node.value = value;
    return node;
  }
  function sourceLink(path, t) {
    const link = make("a", t.source);
    link.href = "https://github.com/rkfsociety/EvoHime/blob/main/" + path;
    return link;
  }
  function render() {
    const lang = language(), t = labels[lang];
    document.querySelectorAll("[data-test-text]").forEach(node => { node.textContent = t[node.dataset.testText]; });
    byId("test-status").textContent = failed ? t.error : data ? "" : t.loading;
    const select = byId("test-metric");
    select.replaceChildren(...metrics.map(key => option(key, t[key])));
    select.value = metric;
    if (!data) return;
    const filterNodes = dimensions.map(key => {
      const label = make("label", t[key]);
      const control = make("select");
      control.append(option("", t.all));
      const values = [...new Set(data.runs.map(run => run[key]).filter(value => value !== null && value !== undefined))].sort();
      for (const value of values) control.append(option(value, t[value] || value));
      if (data.runs.some(run => run[key] == null)) control.append(option("__unknown", t.unknown));
      control.value = filters[key] || "";
      control.addEventListener("change", () => {
        filters[key] = control.value;
        render();
        byId("test-filters").querySelectorAll("select")[dimensions.indexOf(key)].focus();
      });
      label.append(control);
      return label;
    });
    byId("test-filters").replaceChildren(...filterNodes);
    const runs = data.runs.filter(run => dimensions.every(key => !filters[key] || (filters[key] === "__unknown" ? run[key] == null : run[key] === filters[key])));
    const number = n => new Intl.NumberFormat(lang).format(n);
    const measured = runs.filter(run => Number.isFinite(run.metrics[metric]));
    const max = Math.max(1, ...measured.map(run => run.metrics[metric]));
    const bars = measured.map(run => {
      const row = make("div", undefined, "test-bar-row");
      const title = [run.date, run.platform || t.unknown, run.version, run.model, run.phase !== "unknown" ? t[run.phase] : null].filter(Boolean).join(" · ");
      const track = make("div", undefined, "test-track");
      const bar = make("span");
      bar.style.width = (run.metrics[metric] / max * 100) + "%";
      track.append(bar);
      row.append(make("span", title), track, make("strong", number(run.metrics[metric])));
      return row;
    });
    byId("test-bars").replaceChildren(...(bars.length ? bars : [make("p", t.noData)]));
    const comparisons = [];
    const series = [...new Set(runs.map(run => run.series).filter(Boolean))];
    for (const id of series) {
      const before = runs.filter(run => run.series === id && run.phase === "before");
      const after = runs.filter(run => run.series === id && run.phase === "after");
      if (before.length !== 1 || after.length !== 1) continue;
      const a = before[0], b = after[0];
      if (!["platform", "model", "provider", "component"].every(key => a[key] != null && a[key] === b[key])) continue;
      if (!Number.isFinite(a.metrics[metric]) || !Number.isFinite(b.metrics[metric])) continue;
      const delta = b.metrics[metric] - a.metrics[metric];
      const percent = a.metrics[metric] ? " (" + new Intl.NumberFormat(lang, { style: "percent", maximumFractionDigits: 1, signDisplay: "exceptZero" }).format(delta / a.metrics[metric]) + ")" : "";
      comparisons.push(make("p", t.comparison + " · " + id + " · " + number(a.metrics[metric]) + " → " + number(b.metrics[metric]) + " · " + (delta > 0 ? "+" : "") + number(delta) + percent + (a.outcome !== "success" || b.outcome !== "success" ? " · " + t.incompleteComparison : "")));
    }
    byId("test-comparisons").replaceChildren(...comparisons);
    const columns = ["date", ...dimensions, "phase", "outcome", metric];
    const header = make("tr");
    for (const key of columns) {
      const cell = make("th", t[key]);
      cell.scope = "col";
      header.append(cell);
    }
    header.append(make("th", t.source));
    byId("test-head").replaceChildren(header);
    byId("test-body").replaceChildren(...runs.map(run => {
      const row = make("tr");
      const values = [run.date, ...dimensions.map(key => run[key] == null ? t.unknown : t[run[key]] || run[key]), t[run.phase] || t.unknown, t[run.outcome] || t.unknown, Number.isFinite(run.metrics[metric]) ? number(run.metrics[metric]) : t.unknown];
      values.forEach(value => row.append(make("td", value)));
      const cell = make("td");
      cell.append(sourceLink(run.source, t), make("p", run.note[lang]));
      row.append(cell);
      return row;
    }));
    byId("test-issues").replaceChildren(...data.issues.map(issue => {
      const card = make("article", undefined, "card");
      card.append(make("span", [t[issue.area] || issue.area, t[issue.status] || issue.status].join(" · "), "badge " + issue.status),
        make("h3", issue.title[lang]), make("p", issue.note[lang]));
      const history = make("ul");
      for (const entry of issue.history) history.append(make("li", entry.date + " · " + t[entry.status]));
      card.append(history, sourceLink(issue.source, t));
      return card;
    }));
  }
  function validText(value) {
    return value && typeof value.ru === "string" && typeof value.en === "string";
  }
  function validSource(path) {
    return typeof path === "string" && /^docs\/[a-zA-Z0-9_/-]+\.md$/.test(path) && !path.includes("//");
  }
  function validate(value) {
    return value.schemaVersion === 1 && Array.isArray(value.runs) && Array.isArray(value.issues) &&
      new Set(value.runs.map(run => run.id)).size === value.runs.length &&
      new Set(value.issues.map(issue => issue.id)).size === value.issues.length &&
      value.runs.every(run => typeof run.id === "string" && /^\d{4}-\d{2}-\d{2}$/.test(run.date) &&
        dimensions.every(key => run[key] == null || typeof run[key] === "string") &&
        ["before", "after", "unknown"].includes(run.phase) &&
        ["unknown", "no_changes", "success", "failed", "partial"].includes(run.outcome) &&
        run.metrics && Object.entries(run.metrics).every(([key, n]) => metrics.includes(key) && Number.isFinite(n) && n >= 0) &&
        validText(run.note) && validSource(run.source)) &&
      value.issues.every(issue => typeof issue.id === "string" && ["core", "agents", "hive", "installer", "updater", "ui"].includes(issue.area) &&
        ["open", "partial", "resolved"].includes(issue.status) && validText(issue.title) && validText(issue.note) && validSource(issue.source) &&
        Array.isArray(issue.history) && issue.history.every(entry => /^\d{4}-\d{2}-\d{2}$/.test(entry.date) && ["open", "partial", "resolved"].includes(entry.status)));
  }
  byId("test-metric").addEventListener("change", event => { metric = event.target.value; render(); });
  document.addEventListener("evohime-language", render);
  render();
  fetch("testing.json", { cache: "no-cache" }).then(response => {
    if (!response.ok) throw new Error("Unavailable");
    return response.json();
  }).then(value => {
    if (!validate(value)) throw new Error("Invalid history");
    data = value;
    render();
  }).catch(() => { failed = true; render(); });
})();
