# План 208.3 — IPC и настройки Auto/Manual

## Scope и пользовательский контракт

1. В ProviderForm включить Auto по умолчанию для новых профилей и моделей.
   Добавить явный переключатель Manual с прежними четырьмя редактируемыми
   полями. Существующие ненулевые значения показывать как сохранённые Manual.
2. В Hive settings отобразить тот же режим и оценки в собственном scope.
   Все Hive агенты используют одну запись на route/model; Chat использует свою
   запись, даже если выбран тот же provider и model.
3. Возвращение к Auto применяет последний сохранённый estimate; оно не удаляет
   профиль, не сбрасывает Chat/Hive history и не переписывает ручные значения.
4. Показывать эффективные значения RPM/RPH/RP4H/RPD, статус оценки
   (`unknown`, `provisional`, `learned`), источник и время обновления. Для
   производных RPH/RP4H/RPD явно подписать, что это оценка на основе RPM.
5. Через authenticated typed IPC передавать только bounded summaries и
   настроечный intent. Renderer остаётся представлением; storage, алгоритм,
   dispatch и retry принадлежат Core.
6. Не добавлять управление wait/cooldown и новые кнопки повтора. Ожидание —
   штатная часть выполнения текущей задачи; текущий task/progress projection
   может сообщить состояние ожидания без отображения технических деталей.

## Зависимости

### Блокирующие

- План 208.1 typed settings/state projection; план 208.2 effective caps и
  runtime status; действующий ProviderForm, OperationsPanel и authenticated IPC.

### Опциональные

- Существующая модель provider catalog для отображения известных provider
  capabilities; отсутствие такой информации не блокирует Auto.

## Privacy и recovery

- UI не получает credentials, сырые provider error bodies, headers целиком,
  prompt или dispatch payload.
- Неизвестные/устаревшие IPC поля отображаются как `unknown`, никогда как
  нулевой или безлимитный cap.
- Переключение модели, provider profile или scope обновляет summary после Core
  confirmation; stale projection заменяется новым snapshot.

## Verification

- ProviderForm: default Auto, старые profiles Manual, ручное редактирование,
  возврат к Auto, разные модели и незаполненные значения.
- OperationsPanel: Hive scope не смешивается с Chat, одинаковые caps не
  объединяют usage; summary корректно показывает unknown/derived/learned.
- IPC schema/typecheck, auth/allow-list, bounded validation, redaction и stale
  snapshot tests; keyboard/accessibility для переключателя.

## Критерии выхода

- [ ] Пользователь не вводит caps для нового API model.
- [ ] Ручная конфигурация остаётся доступной и совместима с существующими
      profile JSON.
- [ ] Chat и Hive явно показывают самостоятельные estimates и режим.
