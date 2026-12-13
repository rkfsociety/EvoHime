package com.evohime.android;
import org.junit.Test;
import static org.junit.Assert.*;
public class CoreReportTest {
    @Test public void recognizesNativeReports(){
        String report="Rust / SQLite: OK\nSchema: 187\nCore 0.1.0: running\nHive: storage ready (schema 5)";
        assertEquals(1,CoreReport.state(report));
        assertEquals("Хранилище: готово",CoreReport.storage(report));
        assertEquals("Улей: хранилище готово",CoreReport.hive(report));
        assertEquals(0,CoreReport.state("Core: stopped\nHive: stopped"));
        assertEquals(-1,CoreReport.state("Error: already running"));
        assertEquals(-1,CoreReport.state(null));
    }
}
