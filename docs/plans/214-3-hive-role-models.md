# 214.3. Понятный выбор и проекция модели в Улье

Blocking: [214.2](214-2-hive-role-models.md) — подтверждённый runtime
и typed storage. Optional: 213 — единый UI/дизайн настроек.

## IPC и интерфейс

Переиспользовать `ipc_bridge_hive_state.rs::set_hive_setting` и
аутентифицированный Shell setter, existing catalog и settings revision;
не добавлять frontend-owned storage/эффект. Запрос содержит только
известную настройку role/pair и expected revision, никакой сырой
команды, пути, токена или model-generated grant. Ответ сообщает
accepted/rejected, фактическое сохранённое значение/revision, короткую
причину и конфликты. Electron enqueue ACK не равен durable save:
подтвердить точное значение из Core snapshot/ответа по correlation,
затем показать «сохранено». Модельные aliases только из текущего каталога.

В существующем экране «Модель и лимиты» Улья:
- общая модель/reasoning (как сейчас);
- компактные строки «Королева» / «Все исполнители»;
- по раскрытию — конкретные поддерживаемые роли;
- в каждой строке «Как в общих настройках» / точная выбранная модель,
  уровень рассуждений отдельно и только допустимые варианты.
  При наследовании явно показать effective pair.
- короткое пояснение: изменения действуют на новые Queen tasks, не на
  уже начатые; лимиты аккаунта общие, установленный проектный предел
  агентов и адаптер batch cap отдельно.

`HiveAgentSessionProjection` уже имеет backend/model/status. Расширить
typed projection только подтверждённым pinned effort и безопасным
selected-vs-effective состоянием; старая запись неизвестный effort
отображается как «—». Для Queen показывать реальное закреплённое
назначение, а не глобальный default; для child — его actual role/model/
effort из session record. Коррелировать status к точному assignment,
не отдавать thread/turn id, raw prompt или account data. При недоступной
модели/лимите показать фактическую причину, а не обещание fallback.
Core snapshot основная истина; daemon переносит только подтверждённое
совместимое projection. Не придумывать поддержку в Android/API/portable
до реализации их backend; явно обозначить недоступность.

## Recovery, rollback, tests

При ошибке save не изменять UI state подтверждённой политики, сохранить
проект, права, существующие задачи и историю. Один reset inheritance —
явный durable setter; возможность вернуть раньше сохранённый выбор.
Проверить RU/EN, compact ширину, управление мышью/клавиатурой, выбор Queen
и workers, конкретную роль и наследование, валидные и несовместимые effort,
старый Core без поля, Core unavailable и stale snapshot, текущие tasks
с прежними pins, реальную причину квоты. CI только по AGENTS.
