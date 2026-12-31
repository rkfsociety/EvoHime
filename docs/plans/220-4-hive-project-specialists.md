# 220.4 — CI, ручная приёмка и критерии закрытия

Статус: Интеграционный пакет прошёл CI и опубликован. Живая приёмка остаётся открытой, включая фактический рабочий цикл, отмену и подписанный API на установленном Windows.

31.12.2026: подписанный транспорт специалистов проверен в [CLI CI 52870878443](https://github.com/rkfsociety/EvoHime/actions/runs/52870878443) для `2a136ed2d6f410a3163b794dc18cb1f27931c589`. Проверены отказ старого разрешения, явное разрешение, изменённая подпись, проекция списка и ограничения размера. Комплект [1400](https://github.com/rkfsociety/EvoHime/releases/tag/compatibility-v0.0.1400) опубликован из `776d54908fb810faf82ba603b8cf05f7375a898b`; [Core CI](https://github.com/rkfsociety/EvoHime/actions/runs/52877032358) и связанные обязательные workflow успешны. Метаданные опубликованных артефактов проверены; скачивание и проверка установленного приложения не выполнялись. Галочки ниже оставлены открытыми до живой проверки.

Blocking: [220.1](./220-1-hive-project-specialists.md), [220.2](./220-2-hive-project-specialists.md), [220.3](./220-3-hive-project-specialists.md), исходный зелёный CI, verified installed release. Не запускать модель или менять проект пользователя без явной постановки. Сборки и тесты только CI согласно AGENTS.md.

## Приёмка

1. Unit/schema/storage: полный набор [220.1](./220-1-hive-project-specialists.md); проверить реальную запись SQLite и rollback, а не только наличие структуры. Проверить, что все новые тесты действительно обнаруживаются и выполняются CI.
2. Integration: [220.2](./220-2-hive-project-specialists.md) и [220.3](./220-3-hive-project-specialists.md), actual outgoing model payload/adapter, точная ревизия, model/route, lifecycle. Отдельно verify отсутствие вызова модели при startup, create, edit, activate; запуск только через существующий явный Start. Снимки UI не заменяют фактическую интеграцию. Не ломать существующие dynamic role paths.
3. Release: проверенный diff, версии и русские release notes только действительно изменённых модулей, prepush checks, обычный push main, все обязательные workflow/release manifests/asset digests. Никаких локальных сборок, подмены файлов установленной версии, обхода permissions или force-push. Если test-only правка — version bump не нужен; suite всё равно должен выполняться.
4. Живая ручная приёмка отдельным этапом. Install verified release via normal update and static metadata check. Manual UI in disposable registered project A/B: create two specialists with unique harmless instructions (e.g. append synthetic label to read-only summary), different priority, model selected from known allowed route; inspect settings after restart without running; verify project B not seeing A. Grant narrow signed API explicitly once if supported; signed CRUD/list/readback expected rev/hash and cross-project denied, no arbitrary endpoint. Existing explicit Start only; no model requests before it. Trigger one normal Hive goal of that type, not ordinary chat; inspect actual assigned id/rev/hash/model/effective routing reason in task trace, verify synthetic marker in actual child result. Distinct second type/no-match dynamic; busy/unavailable controlled negative without causing paid usage. Stop safely; no test mutation/commit of real project. Report exact installed module/SHA, project/task IDs, model requests and handoff/result evidence. No claim that output marker alone proves instructions—the CI actual payload test is necessary too. No templates until user has seen real manual setup and successful priority/handoff.
5. Сравнить короткий контрольный сценарий с обычной динамической делегацией (неэффективность, если наблюдаема, а не обещание ускорения): одинаковая read-only задача, выбранная модель/route, конкретный specialist ID/инструкция, фактическое количество запросов и результат. Разные модели или неравные условия не дают основания утверждать экономию. Не делать лишние запросы ради измерения.

## Recovery и rollback

Измеримо подтвердить recovery после закрытия application, перезапуска, запрета доступа, недоступного backend и занятости всех подходящих специалистов. Не пересоздавать task/assignment после неизвестной квитанции. Откат отключает новые назначения, не уничтожает существующие данные, не заменяет paused/blocked на ненамеренного dynamic worker. Отдельно проверить, что прежние проекты без специалистов деградируют к действующему безопасному dynamic поведению.

## Критерии закрытия

- [ ] Два независимых проекта, разные спеки, точное сопоставление/приоритет, no-match fallback, busy/paused/retired, cross-project isolation.
- [ ] Повторное открытие, правка в ходе задания, точная runtime revision и новый запуск; инструкция действительно дошла до модели.
- [ ] Проверена настройка и фактическая модель/effort, квоты и блокировка недоступного маршрута без silent paid fallback.
- [ ] Реальные ручные UI и подписанный API работают, не запускают работу при конфигурации, не расширяют разрешения.
- [ ] Все обязательные CI, release manifests и живой результат подтверждены точными SHA, модулями и обезличенными receipt/event IDs; компромиссы явно задокументированы.
- [ ] Только после принятия ручного MVP можно обсуждать сохранение/импорт шаблонов и перенос конфигурации между проектами. Шаблоны не входят в план 220.

Незавершённое или неподтверждённое не считать доступной функцией. После закрытия переносить контракт, evidence и фактическое состояние в существующие канонические документы; не дублировать их бесконечно в плановых файлах.

## Дополнение 31.12.2026: проверка повторно используемой процедуры

После принятия ручного сценария 220 не вводить второй registry или шаблоны преждевременно. Сопоставить реальный specialist handoff с 193/215/216: точная revision инструкции, scope/capabilities, pinned route, обязательные критерии, уже принятые facts/refs и remaining work. Два подходящих специалиста одной общей задачи не обязаны заново обследовать проект; новая целевая проверка сохраняется, если evidence отсутствует, изменилась ревизия или необходима независимая валидация. Процедура версионируется через существующие skills/project instruction/role profile владельцы, не дублирует память. Сравнить успешно принятый результат одной безопасной задачи с/без specialist procedure на равной базе/модели и правах: фактические requests/reads, usage при наличии, правильность instruction and role marker; no PAID fallback и отсутствие model request при создании/выборе профиля. Это добавляет критерий эффективности к вышеуказанной live acceptance, не закрывает 220 и не разрешает реализацию шаблонов сейчас.
