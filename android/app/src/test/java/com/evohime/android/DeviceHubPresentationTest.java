package com.evohime.android;

import org.json.JSONObject;
import org.junit.Test;
import static org.junit.Assert.*;

public class DeviceHubPresentationTest {
    @Test
    public void parsesSnapshotAndShowsExplicitBlockedStatusForUnpairedAndRevokedDevices() throws Exception {
        String json = "{"
                + "\"schema_version\":1,"
                + "\"emergency_stop\":false,"
                + "\"execution_enabled\":false,"
                + "\"devices\":["
                + "  {"
                + "    \"device_id\":\"11111111-1111-4111-8111-111111111111\","
                + "    \"display_name\":\"Домашний ПК\","
                + "    \"transport\":\"lan\","
                + "    \"endpoint\":\"192.168.1.40:7443\","
                + "    \"trust_state\":\"unpaired\","
                + "    \"connection_state\":\"disconnected\","
                + "    \"generation\":1,"
                + "    \"active_grant_count\":0,"
                + "    \"commands_allowed\":false,"
                + "    \"fingerprint_preview\":null"
                + "  },"
                + "  {"
                + "    \"device_id\":\"22222222-2222-4222-8222-222222222222\","
                + "    \"display_name\":\"Старый сервер\","
                + "    \"transport\":\"ssh\","
                + "    \"endpoint\":\"10.0.0.8:22\","
                + "    \"trust_state\":\"revoked\","
                + "    \"connection_state\":\"disconnected\","
                + "    \"generation\":4,"
                + "    \"active_grant_count\":0,"
                + "    \"commands_allowed\":false,"
                + "    \"fingerprint_preview\":\"aabbccddeeff\""
                + "  }"
                + "]"
                + "}";

        DeviceHubPresentation.Snapshot snapshot = DeviceHubPresentation.parseSnapshot(json);
        assertFalse(snapshot.emergencyStop);
        assertFalse(snapshot.executionEnabled);
        assertEquals(2, snapshot.devices.size());

        DeviceHubPresentation.DeviceItem first = snapshot.devices.get(0);
        assertEquals("Домашний ПК", first.displayName);
        assertEquals("Не подключено", DeviceHubPresentation.connectionLabel(first.connectionState));
        assertTrue(DeviceHubPresentation.trustLabel(first.trustState).contains("заблокированы"));
        assertTrue(DeviceHubPresentation.accessSummary(first, false).contains("не отправляются"));

        DeviceHubPresentation.DeviceItem second = snapshot.devices.get(1);
        assertEquals("Доступ отозван", DeviceHubPresentation.trustLabel(second.trustState));
        assertTrue(DeviceHubPresentation.accessSummary(second, false).contains("отозван"));
        assertEquals("2 устройства · управление недоступно", DeviceHubPresentation.sectionSummary(snapshot));
    }

    @Test
    public void validatesInputsAndBuildsBoundedAddPayload() throws Exception {
        assertFalse(DeviceHubPresentation.validateName("").isEmpty());
        assertFalse(DeviceHubPresentation.validateName("Bad\nName").isEmpty());
        assertEquals("", DeviceHubPresentation.validateName("Рабочий ПК"));

        assertFalse(DeviceHubPresentation.validateEndpoint("").isEmpty());
        assertFalse(DeviceHubPresentation.validateEndpoint("192.168.1.1 8080").isEmpty());
        assertEquals("", DeviceHubPresentation.validateEndpoint("192.168.1.1:7443"));
        assertFalse(DeviceHubPresentation.validateEndpoint("https://user:password@host").isEmpty());
        assertFalse(DeviceHubPresentation.validateEndpoint("https://host?token=secret").isEmpty());

        String payload = DeviceHubPresentation.buildAddPayload("  Рабочий ПК  ", 1, " 10.0.0.5:22 ");
        JSONObject parsed = new JSONObject(payload);
        assertEquals("Рабочий ПК", parsed.getString("name"));
        assertEquals("ssh", parsed.getString("transport"));
        assertEquals("10.0.0.5:22", parsed.getString("endpoint"));
    }

    @Test
    public void missingExecutionCapabilityCannotEnableCommands() throws Exception {
        JSONObject snapshotJson = new JSONObject();
        snapshotJson.put("devices", new org.json.JSONArray().put(new JSONObject()
                .put("device_id", "33333333-3333-4333-8333-333333333333")
                .put("display_name", "Controller")
                .put("transport", "lan")
                .put("endpoint", "10.0.0.1:443")
                .put("trust_state", "trusted")
                .put("connection_state", "disconnected")
                .put("active_grant_count", 1)
                .put("commands_allowed", true)));
        DeviceHubPresentation.Snapshot snapshot = DeviceHubPresentation.parseSnapshot(snapshotJson.toString());
        assertFalse(snapshot.executionEnabled);
        assertFalse(snapshot.devices.get(0).commandsAllowed);
        assertTrue(DeviceHubPresentation.accessSummary(snapshot.devices.get(0), false).contains("недоступны"));
    }

    @Test
    public void emergencyStopOverridesAccessSummary() throws Exception {
        String json = "{"
                + "\"schema_version\":1,"
                + "\"emergency_stop\":true,"
                + "\"execution_enabled\":false,"
                + "\"devices\":[{"
                + "  \"device_id\":\"33333333-3333-4333-8333-333333333333\","
                + "  \"display_name\":\"Контроллер\","
                + "  \"transport\":\"usb_serial\","
                + "  \"endpoint\":\"usb:0403:6001\","
                + "  \"trust_state\":\"trusted\","
                + "  \"connection_state\":\"disconnected\","
                + "  \"generation\":3,"
                + "  \"active_grant_count\":2,"
                + "  \"commands_allowed\":false,"
                + "  \"fingerprint_preview\":\"112233445566\""
                + "}]}";
        DeviceHubPresentation.Snapshot snapshot = DeviceHubPresentation.parseSnapshot(json);
        assertTrue(snapshot.emergencyStop);
        assertTrue(DeviceHubPresentation.sectionSummary(snapshot).contains("Аварийная остановка"));
        assertTrue(DeviceHubPresentation.accessSummary(snapshot.devices.get(0), true).contains("аварийная остановка"));
    }
}
