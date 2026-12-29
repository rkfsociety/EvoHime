# План 210.0 — Eva Device Hub: управление внешними устройствами с Android

Статус: Частично: локальный реестр устройств, миграция v191 и Android UI опубликованы. Реализовать pairing одного доверенного устройства и безопасный read-only status. Цель — управление доверенными устройствами по LAN, USB OTG и Bluetooth без обязательного облака.

## Основание
В android/native/src/mobile_tools.rs действует ограниченный allowlist и PortableToolHost; AndroidManifest.xml разрешает INTERNET, запрещает cleartext traffic, использует foreground dataSync. В crates/evohime-computer-use/src/mobile_device_automation_runtime.rs контракт v1 metadata-only, external_effect=false; не выдавать его за исполнитель. План 187 отвечает за Windows Computer Use; его backend переиспользовать, не дублировать. Перед реализацией сверить актуальный код, current-state, architecture, security и manifest.

## Scope и очередность
MVP: ручное добавление и ограниченное mDNS/NSD обнаружение, pairing, read-only status, SSH с pinning и узкими командами, Windows companion через защищённый LAN, USB serial fixture. Далее ADB (явная авторизация владельца, wireless debugging/USB host при поддержке), BLE GATT, MQTT TLS, HTTPS API, Wake-on-LAN (не подтверждает включение), принтеры и Home Assistant через документированные API. USB не даёт универсального управления: проверять host mode, кабель, питание, класс устройства и разрешение. Windows GUI только после готовности соответствующих операций 187; без них статус unavailable. Интернет-доступ через VPN/явно настроенный защищённый канал — отдельный этап, не открывать порт автоматически.

## Зависимости
Blocking: portable policy/approval/receipt, безопасное хранилище, Android lifecycle; 184/185 для полного trace/behavior acceptance; 187 для Windows GUI; 203 для границ сервисов. Optional: 195 для declarative extensions, 194 для общей проекции фоновых задач. Не блокировать read-only MVP незавершённым GUI.

## Этапы
- [210.1](210-1-android-device-hub.md)
- [210.2](210-2-android-device-hub.md)
- [210.3](210-3-android-device-hub.md)
- [210.4](210-4-android-device-hub.md)

## Recovery / rollback / evidence
По умолчанию read-only; feature flags по адаптерам; отключение отзывает leases и закрывает соединения, сохраняет redacted receipts. UnknownOutcome после возможного dispatch, независимая проверка эффекта. Закрытие только после всех gates этапа 4.

## Общие ограничения
Core/portable runtime владеет политикой, состоянием и результатом; Android Java/JNI — адаптер ОС, UI — проекция. Не создавать второй ToolRegistry, scheduler, approval engine или model gateway. Использовать существующие контракты по мере доступности на Android; отсутствующий portable gate означает unavailable, не обход. Только собственные или явно авторизованные устройства. Не требовать root, не обходить системные разрешения. Модель и провайдер не переключаются автоматически.
