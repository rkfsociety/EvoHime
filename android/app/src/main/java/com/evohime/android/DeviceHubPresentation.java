package com.evohime.android;

import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Pure presentation and input-validation helpers for the Eva Device Hub registry (plan 210.1).
 * Never holds credentials, secret values, or authorization policy decisions.
 */
final class DeviceHubPresentation {
    private static final int MAX_NAME_BYTES = 120;
    private static final int MAX_ENDPOINT_BYTES = 256;

    static final List<String> TRANSPORT_IDS = Collections.unmodifiableList(Arrays.asList(
            "lan",
            "ssh",
            "usb_serial",
            "bluetooth_le",
            "https_api",
            "mqtt_tls",
            "windows_companion"
    ));

    static final List<String> TRANSPORT_LABELS = Collections.unmodifiableList(Arrays.asList(
            "Локальная сеть (LAN)",
            "SSH",
            "USB Serial (OTG)",
            "Bluetooth LE",
            "HTTPS API",
            "MQTT (TLS)",
            "Windows-компаньон"
    ));

    static final class DeviceItem {
        final String deviceId;
        final String displayName;
        final String transport;
        final String endpoint;
        final String trustState;
        final String connectionState;
        final long generation;
        final int activeGrantCount;
        final boolean commandsAllowed;
        final String fingerprintPreview;

        DeviceItem(
                String deviceId,
                String displayName,
                String transport,
                String endpoint,
                String trustState,
                String connectionState,
                long generation,
                int activeGrantCount,
                boolean commandsAllowed,
                String fingerprintPreview) {
            this.deviceId = deviceId;
            this.displayName = displayName;
            this.transport = transport;
            this.endpoint = endpoint;
            this.trustState = trustState;
            this.connectionState = connectionState;
            this.generation = generation;
            this.activeGrantCount = activeGrantCount;
            this.commandsAllowed = commandsAllowed;
            this.fingerprintPreview = fingerprintPreview;
        }
    }

    static final class Snapshot {
        final boolean emergencyStop;
        final boolean executionEnabled;
        final List<DeviceItem> devices;

        Snapshot(boolean emergencyStop, boolean executionEnabled, List<DeviceItem> devices) {
            this.emergencyStop = emergencyStop;
            this.executionEnabled = executionEnabled;
            this.devices = Collections.unmodifiableList(devices);
        }
    }

    private DeviceHubPresentation() {}

    static Snapshot parseSnapshot(String rawJson) throws JSONException {
        JSONObject root = new JSONObject(rawJson);
        boolean emergencyStop = root.optBoolean("emergency_stop", false);
        boolean executionEnabled = root.optBoolean("execution_enabled", false);
        JSONArray array = root.optJSONArray("devices");
        ArrayList<DeviceItem> items = new ArrayList<>();
        if (array != null) {
            for (int i = 0; i < array.length(); i++) {
                JSONObject row = array.getJSONObject(i);
                String preview = row.isNull("fingerprint_preview") ? "" : row.optString("fingerprint_preview", "");
                items.add(new DeviceItem(
                        row.getString("device_id"),
                        row.getString("display_name"),
                        row.getString("transport"),
                        row.getString("endpoint"),
                        row.getString("trust_state"),
                        row.getString("connection_state"),
                        row.optLong("generation", 1L),
                        row.optInt("active_grant_count", 0),
                        executionEnabled && !emergencyStop && row.optBoolean("commands_allowed", false),
                        preview
                ));
            }
        }
        return new Snapshot(emergencyStop, executionEnabled, items);
    }

    static String validateName(String raw) {
        if (raw == null) return "Укажите название устройства";
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) return "Укажите название устройства";
        if (trimmed.getBytes(StandardCharsets.UTF_8).length > MAX_NAME_BYTES) {
            return "Название слишком длинное (до 120 байт)";
        }
        if (containsControlChar(trimmed)) return "Название содержит недопустимые символы";
        return "";
    }

    static String validateEndpoint(String raw) {
        if (raw == null) return "Укажите адрес или идентификатор подключения";
        String trimmed = raw.trim();
        if (trimmed.isEmpty()) return "Укажите адрес или идентификатор подключения";
        if (trimmed.getBytes(StandardCharsets.UTF_8).length > MAX_ENDPOINT_BYTES) {
            return "Адрес слишком длинный (до 256 байт)";
        }
        for (int i = 0; i < trimmed.length(); i++) {
            char ch = trimmed.charAt(i);
            if (Character.isISOControl(ch) || Character.isWhitespace(ch)) {
                return "Адрес не должен содержать пробелы или служебные символы";
            }
            if (ch == '@' || ch == '?' || ch == '#' || ch == '=') {
                return "Укажите адрес без логина, пароля, токена или параметров";
            }
        }
        return "";
    }

    static String buildAddPayload(String name, int transportIndex, String endpoint) throws JSONException {
        int safeIndex = transportIndex >= 0 && transportIndex < TRANSPORT_IDS.size() ? transportIndex : 0;
        JSONObject payload = new JSONObject();
        payload.put("name", name.trim());
        payload.put("transport", TRANSPORT_IDS.get(safeIndex));
        payload.put("endpoint", endpoint.trim());
        return payload.toString();
    }

    static String transportLabel(String transport) {
        if (transport == null) return "Неизвестный транспорт";
        switch (transport) {
            case "lan": return "LAN";
            case "ssh": return "SSH";
            case "usb_serial": return "USB Serial";
            case "bluetooth_le": return "Bluetooth LE";
            case "https_api": return "HTTPS API";
            case "mqtt_tls": return "MQTT TLS";
            case "adb": return "ADB";
            case "windows_companion": return "Windows-компаньон";
            default: return transport;
        }
    }

    static String trustLabel(String trustState) {
        if (trustState == null) return "Доверие не подтверждено";
        switch (trustState) {
            case "unpaired": return "Не сопряжено · команды заблокированы";
            case "pairing_pending": return "Ожидает подтверждения сопряжения";
            case "trusted": return "Доверие требует проверки";
            case "revoked": return "Доступ отозван";
            default: return "Доверие не подтверждено";
        }
    }

    static String connectionLabel(String connectionState) {
        if (connectionState == null) return "Не подключено";
        switch (connectionState) {
            case "disconnected": return "Не подключено";
            case "connecting": return "Подключение…";
            case "connected": return "Подключено";
            case "offline": return "Офлайн";
            case "error": return "Ошибка подключения";
            default: return "Не подключено";
        }
    }

    static String accessSummary(DeviceItem item, boolean emergencyStop) {
        if (emergencyStop) return "Команды остановлены (аварийная остановка)";
        if ("revoked".equals(item.trustState)) return "Доступ отозван · команды заблокированы";
        if (!"trusted".equals(item.trustState)) return "Без сопряжения команды не отправляются";
        if (item.activeGrantCount <= 0) return "Сопряжено · разрешений на команды нет";
        if (!item.commandsAllowed) return "Команды недоступны · требуется проверенное подключение";
        return "Активных разрешений: " + item.activeGrantCount;
    }

    static String sectionSummary(Snapshot snapshot) {
        if (snapshot == null) return "Локальный реестр устройств";
        if (snapshot.emergencyStop) return "Аварийная остановка · устройств: " + snapshot.devices.size();
        int total = snapshot.devices.size();
        if (total == 0) return "Нет добавленных устройств · управление недоступно";
        if (!snapshot.executionEnabled) return deviceCount(total) + " · управление недоступно";
        int trusted = 0;
        for (DeviceItem item : snapshot.devices) {
            if ("trusted".equals(item.trustState)) trusted++;
        }
        return deviceCount(total) + " · доверенных: " + trusted;
    }

    static String deviceCount(int count) {
        int last = count % 10;
        int pair = count % 100;
        if (pair >= 11 && pair <= 14) return count + " устройств";
        if (last == 1) return count + " устройство";
        if (last >= 2 && last <= 4) return count + " устройства";
        return count + " устройств";
    }

    private static boolean containsControlChar(String text) {
        for (int i = 0; i < text.length(); i++) {
            if (Character.isISOControl(text.charAt(i))) return true;
        }
        return false;
    }
}
