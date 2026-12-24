# Hive: длительный тест Windows / Windows long-run audit — 2026-12-24

## Наблюдения / Observations

- Улей продолжил работу после закрытия окна (не выхода из приложения). Версия всего периода наблюдения не подтверждена; версия после обновления не распространяется на исторические события.
- Hive continued after window closure (not app exit). The runtime version for the entire observation period is unverified; the version after the update does not identify historical events.
- Из 138 событий состояния: 46 in-flight, 32 provider_rate_limited, 12 provider_window_exhausted, 6 recovery-dispatched. В десяти задачах до обновления: 2 завершённых обследования, 6 остановок по бюджету, 2 ошибки. Пять опубликованных коммитов подтверждены независимо; CI для этих SHA не подтверждён.
- Of 138 state events: 46 in-flight, 32 provider_rate_limited, 12 provider_window_exhausted, 6 recovery-dispatched. Ten pre-update tasks included two completed surveys, six budget stops and two failures. Five published commits were independently confirmed; CI for those revisions was not confirmed.
- Rout.my / Qwen 4 35B: 452 успешных ответа, четыре сбоя, один активный запрос на момент наблюдения; 7 589 031 токен API, 2 975 209 cache-read. Эти агрегаты включают наблюдение после перезапуска, не являются стоимостью или остатком квоты. 301 из 458 допусков запроса были отложены, медиана ожидания 1,744 с, максимум 73,922 с.
- Rout.my / Qwen 4 35B: 452 successful responses, four failures, one active request at observation time; 7,589,031 API tokens, 2,975,209 cache-read tokens. These aggregates include the observation after restart and are neither charges nor quota remaining. 301 of 458 request admissions were delayed, median wait 1.744 s, maximum 73.922 s.
- Настроенный предел — 9 RPM. Отдельный признак паузы провайдера не доказательство исчерпания токенов: в терминальных событиях нет подтверждённого HTTP 429; зарегистрированные ошибки транспорта/конфигурации не дают основания утверждать о новом лимите.
- Configured limit: 9 RPM. A provider pause is not proof of token exhaustion: no confirmed HTTP 429 appeared in terminal events; observed transport/configuration failures do not establish a new quota.

## Причины в исходниках / Source findings

- Положительные подтверждения дочерних агентов не всегда учитывались как прогресс родительского цикла; публикация могла вызвать принудительный финальный ответ до недостающей проверки. Это объясняет возможность ложного idle/duplicate статуса, но не подтверждает, что все исторические задачи выполнили требования.
- Typed child evidence did not always count as parent-loop progress; publication could force a final answer before missing verification. This explains possible false idle/duplicate outcomes, but does not prove that historical tasks met all requirements.
- Смешаны пользовательские окна бюджета, квоты аккаунта и сигнал провайдера. Они должны отображаться раздельно, без ослабления ограничений и без выдуманного времени восстановления.
- User budget windows, account quota and provider signals were conflated. They should be distinguished without weakening limits or inventing reset times.

Повтор после публикации требуется: подтвердить непрерывную работу, реальную проверку конкретного коммита, корректное ожидание и восстановление, отсутствие повторных публикаций. Логи и приватные данные проекта не публикуются.

A post-release replay is required to verify continuous operation, actual validation of a specific commit, correct waiting and resumption, and no duplicate publication. Raw logs and private project data are not published.
