# 221.3. Стабильный typed IPC/CLI/MCP и понятное согласие владельца

Blocking: 221.1 и соответствующий подтверждённый lifecycle slice 221.2.
Optional: существующие 194/213/218 projections, без дублирования панели Улья.

## Транспорт и интерфейс

Переиспользовать crates/evohime-cli-protocol/src/client.rs, local_assistant.rs; crates/evohime-cli/src/args.rs, command.rs, windows_client.rs; Core dispatch ipc_bridge_local_assistant.rs и source-pinned scripts/local-assistant-mcp.mjs/test. Additive capability negotiation Core Ready ↔ client; tool discovery отображает только реально поддержанные Core/CLI/adapter операции и текущую grant eligibility либо explicit unavailable. Отклонить extra/duplicate fields, wrong path/IDs и mismatched response; bounded cursor/SHA/revision, response size cap. Tool list не обещает работающий endpoint на старом installed CLI. CLI flags/tests реально парсятся; MCP strict schema fixtures покрывают реальные accepted calls и rejection, не одни invalid inputs.

LocalAssistantAccessPanel.tsx и existing Main/IPC UI: повторное подключение тем же проверенным profile identity не требует новой настройки по умолчанию, но новый fingerprint, новый scope или изменённый grant требуют явного согласия. Один Full toggle включает перечисленные поддерживаемые дополнительные категории, без отдельной второй галочки в том же объёме. Старые grants не расширяются молча. Read-only views показывают status/criterion reason/capability availability, exact selected project/model/route, no misleading completion. Отказ/unknown кратко, с возможным безопасным следующим шагом; технические детали внутри настроек/receipt. Не передавать приватное содержимое чатов, ключи или скрытый экран. Screenshot API — отдельный уже существующий contract; не использовать его для получения чужих chat data.

Обновить каноническую [инструкцию MCP](../architecture/local-assistant-mcp-client.md) точными совместимыми версиями и командами. При установке совпадающий compatibility release не гарантирует обновления отдельно закреплённых source scripts: проверять их digest и совместимость CLI/Core, сохранить стабильную identity profile и owner consent; невозможность подключения извне не обходить GUI, raw IPC/DB или cookie.

## Verification/recovery/rollback

CI Core/CLI/Shell/UI согласно actual changed sources, local-assistant-mcp.test.mjs, packaged/local-assistant validation workflow и exact grant integration, stable version/capability/strict response handling with mixed clients, RU/EN narrow window and Full/legacy/denied. Pagination legal max data under transport budgets. При disconnect bounded readback previously issued ID only; unknown/unsupported fails closed без retry новой операции и без запуска приложения скрытым образом. Rollback скрывает новые tools и UI категории, не расширяет прежние grants, не уничтожает receipts. Evidence: точные schema version, tested command/tool names, module/script hashes и redacted fixtures.
