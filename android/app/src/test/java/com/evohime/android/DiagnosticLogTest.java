package com.evohime.android;
import org.junit.Test;
import static org.junit.Assert.*;
public class DiagnosticLogTest {
    @Test public void stableEventHasOnlyNumericMetadata(){
        assertEquals("123 APK_ERROR 1\n",DiagnosticLog.line(123,DiagnosticLog.Event.APK_ERROR,1));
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
