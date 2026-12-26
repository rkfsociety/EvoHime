# 214.4. Проверка, выпуск и закрытие

Blocking: [214.1](214-1-hive-role-models.md) →
[214.2](214-2-hive-role-models.md) →
[214.3](214-3-hive-role-models.md). Optional: отдельная последующая
поддержка Model Gateway/Android, если реализована и проверена.

## Acceptance

1. Без overrides подтверждённо прежние выбранные модель и reasoning
   одинаковы для Королевы и исполнителей; старые settings/history
   остаются доступны. Никакая квота, модель или backend не меняются
   автоматически при установке версии.
2. В UI явно задаются различные реально доступные model slugs для
   Queen и всех workers; конкретная роль при необходимости отдельно
   наследует/переопределяет пару. Изменения подтверждены Core revision.
3. На существующей read-only тестовой задаче с разрешённым параллельным
   запуском подтвердить в typed lifecycle actual Queen/child models
   и efforts, точные разные assignment IDs, независимые threads,
   совпадающие permissions/scope; наибольшее фактическое перекрытие
   отдельно измерить, не считать выданные поручения активными.
4. При смене настройки во время выполняющейся задачи старые pins
   сохранены; новый Queen run применяет новый допустимый выбор.
   Restart/unknown effect не повторяет старый model turn.
5. Инвалидный model/effort, запрещённый account, исчерпание включённых
   лимитов и отсутствующий receipt дают явный отказ/partial; никакого
   paid resource, serviceTier upgrade, скрытого переключения provider
   или подмены модели. Существующие gates публикации и работы с файлами
   не ослабляются. Проверка не меняет пользовательский выбранный
   backend или доступ к платной работе без явного выбора.

## Release evidence

Тесты контракта, storage, fake app-server, Core cancellation/recovery,
живой typed read-only прогон, IPC carrier и Electron UI. Сборки и тесты
только GitHub Actions по [AGENTS.md](../../AGENTS.md); до установки
подтвердить зелёные проверки и проверенные совместимые модули
Core/Hive/UI (Android только если его код/модуль действительно меняется).
Публикуемый отчёт содержит версии/точный SHA, результат тестов, модель/роль
без credentials и факты timing/concurrency; не сохранять raw prompts,
ответы, идентификаторы account/thread/turn и пути пользователя.

Rollback — отключение overrides без потери истории, старого settings
default и без повторного запуска задач. Не закрывать направление при
отсутствии подтверждённого живого теста. Перенести принятый контракт в
[architecture/hive.md](../architecture/hive.md), состояние в
[current-state.md](../current-state.md), evidence в
[release-evidence.md](../release-evidence.md), обновить каталог/roadmap
и публичные records на фактическую готовность; убрать временные
plan-файлы только после закрытия. API/portable support, если отложена,
остаётся явно незавершённой отдельной задачей, не считается поставленной.
