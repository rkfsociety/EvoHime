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
    @Test public void fullMetadataConstructorPreservesBothReleaseAssetIds() throws Exception {
        AndroidUpdate update=new AndroidUpdate("0.0.256",2000,"sha256:"+HASH,31,32);
        assertEquals(31,update.assetId);assertEquals(32,update.manifestAssetId);
    }
    @Test public void rejectsWrongDownloadAndUntrustedHosts() throws Exception {
        AndroidUpdate update=new AndroidUpdate("0.0.147",2000,"sha256:"+HASH);
        VerifiedAndroidUpdate.verifyDigest(update,2000,HASH);
        try{VerifiedAndroidUpdate.verifyDigest(update,1999,HASH);fail("size");}catch(IOException expected){}
        try{VerifiedAndroidUpdate.verifyDigest(update,2000,HASH.substring(1));fail("digest");}catch(IOException expected){}
        assertTrue(VerifiedAndroidUpdate.allowed(new java.net.URL("https://release-assets.githubusercontent.com/file")));
        assertFalse(VerifiedAndroidUpdate.allowed(new java.net.URL("http://github.com/file")));
        assertFalse(VerifiedAndroidUpdate.allowed(new java.net.URL("https://github.com.example.org/file")));
        assertFalse(VerifiedAndroidUpdate.allowed(new java.net.URL("https://user@github.com/file")));
    }
}
