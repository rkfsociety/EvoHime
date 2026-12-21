package com.evohime.android;

import org.junit.Test;
import java.io.IOException;
import static org.junit.Assert.*;

public final class AndroidUpdateTest {
    private static final String HASH="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    @Test public void comparesVersionsNumerically() throws Exception {
        AndroidUpdate update=new AndroidUpdate("0.0.146",2000,"sha256:"+HASH);
        assertTrue(update.isNewerThan("0.0.99"));
        assertFalse(update.isNewerThan("0.0.146"));
        assertFalse(update.isNewerThan("0.1.0"));
    }
    @Test public void rejectsMalformedMetadata() throws Exception {
        for(String version:new String[]{"0.0","0.0.1000","not-a-version"}){
            try{new AndroidUpdate(version,2000,"sha256:"+HASH);fail("invalid version");}catch(IOException expected){}
        }
        try{new AndroidUpdate("0.0.146",0,"sha256:"+HASH);fail("invalid size");}catch(IOException expected){}
        try{new AndroidUpdate("0.0.146",2000,"");fail("missing digest");}catch(IOException expected){}
    }
    @Test public void refreshPreservesQuery(){
        assertEquals("https://example.test/x?evohime_refresh=1",AndroidUpdate.freshUrl("https://example.test/x",1));
        assertEquals("https://example.test/x?v=1&evohime_refresh=2",AndroidUpdate.freshUrl("https://example.test/x?v=1",2));
    }
}
