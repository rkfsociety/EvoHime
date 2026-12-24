# План 187.4 — GUI regressions, package acceptance и release evidence

Статус: active implementation contract. Этап следует после overview 187.0 и предыдущих этапов этого направления.

## Scope и изменяемые контракты

Complete Windows action fixture matrix, GUI behavioral scenarios and Benchmark evidence; update architecture/current-state/release docs after implementation.

Добавить обязательные acceptance scenarios из 187.0: UIA и custom-rendered fixture без UIA; графические данные → проверка → обновление тестовой панели; CAD-like API artifact creation и независимая проверка геометрии; unknown app discovery и versioned skill reuse; free text-only provider fixture, optional permitted real LiteRouter smoke; emergency stop и восстановление. CI fixtures детерминированы; named third-party app acceptance требует установленного лицензированного/разрешённого приложения и отдельного evidence. BDO и КОМПАС-3D — примеры, не whitelist и не claims of support.

## Зависимости

### Блокирующие

Блокирующие: 187.1–187.3, plans 184/185 evidence and Windows CI fixture availability.

### Опциональные

Интеграции, обозначенные опциональными в overview, не блокируют базовый контракт этого этапа.

## Recovery и rollback

Recheck crash, unknown outcome, stale recreated window, cancel, focus restoration and RDP/session transition; rollback disables admission.

Rollback/disable сохраняет действующие policy и ранее записанные данные; destructive data cleanup требует отдельного migration contract.

## Verification

Focused Windows UIA/E2E proves exact target, focus preservation, explicit foreground approval, refusals and package inclusion.

## Release evidence

Зафиксировать schema/contract versions, focused test/CI evidence, migration/compatibility result, bounded diagnostics и подтверждение recovery/security invariants. Не выдавать плановые проверки за выполненные.

## Критерии выхода

- [ ] Issue #163 acceptance evidence complete; actuator acknowledgement alone is not task success.
- [ ] Расширенные требования этого этапа подтверждены проверками, указанными выше; scope соответствует 187.0.
- [ ] Внутренние ссылки разрешаются и git diff --check проходит.
- [ ] Canonical docs обновляются только после подтверждённого поведения.

### Уточнение после живого теста Core 912 (24.12.2026)

Запуск предшествовал исходному списку окон, поэтому новая цель не была доказана. Core 913 блокирует запуск до полного списка и допускает исправленный вызов; старые окна не становятся допустимой целью. [Разбор](../audit-windows-qwen35b-desktop-912-2026-12-24.md). Приёмка и #176/#177 остаются открытыми.

### Уточнение после живого теста Core 913 (24.12.2026)

Подготовка окна подтверждена; реальное искажение введённого содержимого подтверждено скриншотом. Core 914 / Computer Use 0.0.15 замедляют отправку Unicode и проверяют префиксы без повторного ввода, уточняют имя файла. [Разбор](../audit-windows-qwen35b-desktop-913-2026-12-24.md). Приёмка остаётся открытой.


### Индикатор активного управления (24.12.2026, CI модуля пройден; живая проверка ожидается)

Нативный Computer Use показывает тонкую фиолетовую рамку с подписью
«Ева управляет ПК · Eva controls PC» на мониторе проверенного окна перед
разрешённой командой управления. Рамка состоит из отключённых
нефокусируемых click-through окон и не устанавливает глобальные хуки.
Она не появляется при чтении, наблюдении, ожидании разрешения или
проверке сохранённого файла. После появления рамки цель повторно
проверяется; недоступный индикатор не разрешает выполнить действие.
Время жизни ограничено RAII guard действительной команды, включая
ошибки; остановка рабочего процесса уничтожает окна. Тесты геометрии
нескольких мониторов, исключения read-only операций и завершения
рабочего потока выполняются в CI. Живая проверка на Windows должна
подтвердить видимость при вводе/клике, отсутствие захвата мыши и фокуса,
исчезновение после отказа/остановки, и корректность на разных DPI.

Границы Win32 проверены по [WindowFromPoint](https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-windowfrompoint) и [Layered Windows](https://learn.microsoft.com/windows/win32/desktop/winmsg/window-features): отключённые окна не являются целью hit-test, а layered/transparent окна пропускают мышь. Это документированный контракт API, не замена живой проверке.

Публикация Computer Use 0.0.16 из 91d1a1a6dc6cdba1ca14cdf5daa0e3310d8f6e81: [51602384480](https://github.com/rkfsociety/EvoHime/actions/runs/51602384480), 21 unit + 4 doctest, lint и релиз успешно; все четыре новых теста индикатора прошли. Скачанный бинарник и манифест совместимости 1210 проверены, живая видимость и ввод ещё не подтверждены.
