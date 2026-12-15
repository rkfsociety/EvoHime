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
}
