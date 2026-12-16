package com.evohime.android;

import org.junit.Test;
import java.io.IOException;
import static org.junit.Assert.*;

public final class AndroidUpdateTest {
    private static final String HASH="0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    @Test public void verifiedMetadataCanBeRestoredWithoutNetwork()throws Exception{
        AndroidUpdate original=new AndroidUpdate("0.0.95",2000,"sha256:"+HASH,123);
        AndroidUpdate restored=AndroidUpdate.fromCacheRecord(original.cacheRecord());
        assertEquals(original.version,restored.version);
        assertEquals(original.size,restored.size);
        assertEquals(original.digest,restored.digest);
        assertEquals(original.assetId,restored.assetId);
        assertTrue(restored.isNewerThan("0.0.94"));
        assertFalse(restored.isNewerThan("0.0.95"));
        restored.verifyDownload(2000,HASH);
    }
    @Test public void malformedCacheRecordsAreRejected()throws Exception{
        for(String record:new String[]{"","0.0.95|bad|sha256:"+HASH+"|1","0.0.95|2000|bad|1","0.0.95|2000|sha256:"+HASH+"|-1","0.0.95|2000|sha256:"+HASH+"|1|extra"}){
            try{AndroidUpdate.fromCacheRecord(record);fail("invalid cache record accepted");}catch(IOException expected){}
        }
    }
    @Test public void metadataPinsAssetAndDistinguishesReleaseVersions() throws Exception {
        AndroidUpdate update=new AndroidUpdate("0.0.38",2000,"sha256:"+HASH,123);
        assertTrue(update.isNewerThan("0.0.37"));
        assertFalse(update.isNewerThan("0.0.38"));
        assertFalse(update.isNewerThan("0.1.0"));
        assertEquals("https://api.github.com/repos/rkfsociety/EvoHime/releases/assets/123",update.apiUrl());
        assertTrue(update.downloadUrl().contains("version=0.0.38&asset=123&sha="+HASH));
    }
    @Test public void refreshUsesUniqueQueryWithoutDiscardingExistingParameters(){
        assertEquals("https://example.test/x?evohime_refresh=1",AndroidUpdate.freshUrl("https://example.test/x",1));
        assertEquals("https://example.test/x?v=1&evohime_refresh=2",AndroidUpdate.freshUrl("https://example.test/x?v=1",2));
    }
    @Test public void verificationRequiresBothExactSizeAndHash() throws Exception {
        AndroidUpdate update=new AndroidUpdate("0.0.38",2000,"sha256:"+HASH,123);
        update.verifyDownload(2000,HASH.toUpperCase(java.util.Locale.ROOT));
        for(long size:new long[]{1999,2001}){
            try{update.verifyDownload(size,HASH);fail("size mismatch accepted");}catch(IOException expected){}
        }
        try{update.verifyDownload(2000,"wrong");fail("digest mismatch accepted");}catch(IOException expected){}
    }
    @Test public void malformedMetadataIsRejected() throws Exception {
        for(String version:new String[]{"0.0","0.0.1000","not-a-version"}){
            try{new AndroidUpdate(version,2000,"sha256:"+HASH,123);fail("invalid version");}catch(IOException expected){}
        }
        try{new AndroidUpdate("0.0.38",0,"sha256:"+HASH,123);fail("invalid size");}catch(IOException expected){}
        try{new AndroidUpdate("0.0.38",2000,"",123);fail("missing digest");}catch(IOException expected){}
    }
}
