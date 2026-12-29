package com.evohime.android;
import org.junit.Test;
import static org.junit.Assert.*;
public class DiagnosticLogTest {
    @Test public void exportRejectsMalformedEventsAndUiScopeTokens() throws Exception {
        java.io.File directory=java.nio.file.Files.createTempDirectory("eva-invalid-logs").toFile();
        java.io.File ui=new java.io.File(directory,"android-ui-diagnostics.log");
        java.io.File core=new java.io.File(directory,"android-native-diagnostics.log");
        try {
            java.nio.file.Files.write(ui.toPath(),("100 APK_ERROR 1\n"+
                "101 APK_ERROR 2 secret-provider-response\n"+
                "102 CHAT_OK 0 123456789 987654321\n").getBytes(java.nio.charset.StandardCharsets.UTF_8));
            java.nio.file.Files.write(core.toPath(),("103 provider_timeout 0\n"+
                "104 run_started 1 0 987654321\n"+
                "105 provider_api secret\n").getBytes(java.nio.charset.StandardCharsets.UTF_8));
            java.io.ByteArrayOutputStream output=new java.io.ByteArrayOutputStream();
            DiagnosticLog.export(directory,output,0);
            String report=output.toString("UTF-8");
            assertTrue(report.contains("[APK_ERROR 1]"));
            assertTrue(report.contains("[provider_timeout 0]"));
            assertFalse(report.contains("[APK_ERROR 2]"));
            assertFalse(report.contains("[CHAT_OK 0]"));
            assertFalse(report.contains("[run_started 1]"));
            assertFalse(report.contains("secret-provider-response"));
            assertFalse(report.contains("987654321"));
        } finally {ui.delete();core.delete();directory.delete();}
    }
    @Test public void readableEventsPreserveMeaningWithoutInventingHttpStatus(){
        assertTrue(DiagnosticLog.describe("provider_api",0).contains("неизвестен"));
        assertTrue(DiagnosticLog.describe("provider_api",503).contains("HTTP 503"));
        assertTrue(DiagnosticLog.describe("provider_request",25).contains("26"));
        assertEquals("Техническое событие",DiagnosticLog.describe("unknown",0));
    }
    @Test public void errorClassificationDoesNotExposeRawMessages(){
        assertEquals(1,DiagnosticLog.apkError(new java.io.IOException("Размер APK не совпадает с метаданными")));
        assertEquals(2,DiagnosticLog.apkError(new java.io.IOException("Контрольная сумма SHA-256 не совпадает")));
        assertEquals(0,DiagnosticLog.apkError(new java.io.IOException("secret-provider-response")));
    }
    @Test public void exceptionDetailsExcludeMessagesAndKeepCauses(){
        String details=DiagnosticLog.exceptionDetails(new IllegalStateException("api_key=secret",new java.io.IOException("bearer secret")));
        assertTrue(details.contains("java.lang.IllegalStateException"));
        assertTrue(details.contains("java.io.IOException"));
        assertTrue(details.contains("at "));
        assertFalse(details.contains("secret"));
    }
    @Test public void exportAliasesPeersAndRetainsOnlyObservedOutcomes() throws Exception {
        java.io.File directory=java.nio.file.Files.createTempDirectory("eva-scoped-logs").toFile();
        java.io.File core=new java.io.File(directory,"android-native-diagnostics.log");
        try {
            java.nio.file.Files.write(core.toPath(),(
                "100 run_started 1 723456789012345678 812345678901234567\n"+
                "101 agent_started 1 723456789012345678 812345678901234568\n"+
                "102 task_metric_model_requests 3 723456789012345678 812345678901234568\n"+
                "103 agent_started 2 723456789012345678 812345678901234569\n"+
                "104 agent_outcome 1 723456789012345678 812345678901234568\n"+
                "105 agent_outcome 2 723456789012345678 812345678901234569\n"+
                "106 run_outcome 5 723456789012345678 812345678901234567\n"+
                "107 task_metric_model_requests 7\n"+
                "108 run_started 1 0 812345678901234567\n").getBytes(java.nio.charset.StandardCharsets.UTF_8));
            java.io.ByteArrayOutputStream output=new java.io.ByteArrayOutputStream();
            DiagnosticLog.export(directory,output,0);
            String report=output.toString("UTF-8");
            assertTrue(report.contains("R1/A1 · Начало запуска"));
            assertTrue(report.contains("R1/A2 · Начало работы агента"));
            assertTrue(report.contains("R1/A3 · Начало работы агента"));
            assertTrue(report.contains("R1/A2 · Исход агента · частично"));
            assertTrue(report.contains("R1/A3 · Исход агента · ошибка"));
            assertTrue(report.contains("R1/A1 · Исход запуска · заблокировано"));
            assertTrue(report.contains("[task_metric_model_requests 7]"));
            assertTrue(report.contains("специалистов начато 2, исходов 2, наблюдаемый пик 2"));
            assertFalse(report.contains("723456789012345678"));
            assertFalse(report.contains("81234567890123456"));
            assertEquals(1,report.split("\\[run_started 1\\]",-1).length-1);
        } finally {core.delete();directory.delete();}
    }
    @Test public void exportFiltersBothSourcesByPeriod() throws Exception {
        java.io.File directory=java.nio.file.Files.createTempDirectory("eva-logs").toFile();
        java.io.File ui=new java.io.File(directory,"android-ui-diagnostics.log");
        java.io.File core=new java.io.File(directory,"android-native-diagnostics.log");
        try {
            java.nio.file.Files.write(ui.toPath(),"100 APP_OPEN 29\n300 CHAT_ERROR 0\n".getBytes(java.nio.charset.StandardCharsets.UTF_8));
            java.nio.file.Files.write(core.toPath(),"200 provider_api 503\n50 provider_timeout 0\n".getBytes(java.nio.charset.StandardCharsets.UTF_8));
            java.io.ByteArrayOutputStream output=new java.io.ByteArrayOutputStream();
            DiagnosticLog.export(directory,output,150);
            String report=output.toString("UTF-8");
            assertTrue(report.contains("HTTP 503"));
            assertTrue(report.contains("CHAT_ERROR"));
            assertFalse(report.contains("APP_OPEN"));
            assertFalse(report.contains("provider_timeout"));
        } finally {ui.delete();core.delete();directory.delete();}
    }
}
