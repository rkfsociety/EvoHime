package com.evohime.android;

import java.io.IOException;
import java.net.URL;
import java.util.ArrayList;
import java.util.List;
import org.junit.Test;
import static org.junit.Assert.*;
import static com.evohime.android.AndroidReleaseDiscovery.Source.*;

public class AndroidReleaseDiscoveryTest {
    private static final String HASH="sha256:"+String.join("",java.util.Collections.nCopies(64,"a"));
    private static final String COMMIT=String.join("",java.util.Collections.nCopies(40,"b"));
    private static String manifest(){
        return "{\"version\":\"0.0.155\",\"size\":123,\"digest\":\""+HASH+"\",\"source_commit\":\""+COMMIT+"\"}";
    }
    private static String release(String digest){
        return "{\"tag_name\":\"android-latest\",\"name\":\"EvoHime Android 0.0.155\",\"assets\":["
            +"{\"name\":\"EvoHime-Android.apk\",\"size\":123,\"id\":42,\"digest\":\""+digest+"\"},"
            +"{\"name\":\"latest.json\",\"id\":43}]}";
    }
    @Test public void apiFailureFallsBackToRedirectedManifest() throws Exception {
        List<AndroidReleaseDiscovery.Source> routes=new ArrayList<>();
        List<String> events=new ArrayList<>();
        AndroidUpdate update=AndroidReleaseDiscovery.discover((source,id,trace)->{
            routes.add(source);
            if(source==RELEASE_API)throw new IOException("HTTP 403");
            return manifest();
        },(source,stage,value)->events.add(source+"_"+stage));
        assertEquals("0.0.155",update.version);
        assertEquals(java.util.Arrays.asList(RELEASE_API,RELEASE_JSON),routes);
        assertTrue(events.contains("RELEASE_API_EXCEPTION"));
        assertTrue(events.contains("RELEASE_JSON_FALLBACK"));
        assertTrue(events.contains("RELEASE_JSON_OK"));
    }
    @Test public void incompleteApiAndUnavailableDirectRouteUseManifestAsset() throws Exception {
        AndroidUpdate update=AndroidReleaseDiscovery.discover((source,id,trace)->{
            if(source==RELEASE_API)return release("missing");
            if(source==RELEASE_JSON)throw new java.net.SocketTimeoutException();
            assertEquals(43,id);
            return manifest();
        },(source,stage,value)->{});
        assertEquals(123,update.size);
        assertEquals(COMMIT,AndroidReleaseDiscovery.provenance(update,(source,id,trace)->{
            if(source==RELEASE_JSON)throw new IOException("unavailable");
            if(source==RELEASE_API)return release(HASH);
            assertEquals(43,id);
            return manifest();
        },(source,stage,value)->{}));
    }
    @Test public void refusesMismatchedProvenanceAndUntrustedRedirects() throws Exception {
        AndroidUpdate expected=new AndroidUpdate("0.0.155",124,HASH);
        try{
            AndroidReleaseDiscovery.provenance(expected,(source,id,trace)->
                source==RELEASE_API?release(HASH):manifest(),(source,stage,value)->{});
            fail("mismatched manifest");
        }catch(IOException expectedFailure){}
        assertTrue(AndroidReleaseDiscovery.allowedMetadataUrl(new URL("https://api.github.com/x"),true));
        assertFalse(AndroidReleaseDiscovery.allowedMetadataUrl(new URL("https://api.github.com/x"),false));
        assertTrue(AndroidReleaseDiscovery.allowedMetadataUrl(new URL("https://release-assets.githubusercontent.com/x"),false));
        assertFalse(AndroidReleaseDiscovery.allowedMetadataUrl(new URL("https://github.com.evil.test/x"),true));
        assertFalse(AndroidReleaseDiscovery.allowedMetadataUrl(new URL("http://github.com/x"),true));
        assertFalse(AndroidReleaseDiscovery.allowedMetadataUrl(new URL("https://user@github.com/x"),true));
    }
    @Test public void validApiKeepsAssetIdAndDiagnosticsExcludeMessages() throws Exception {
        AndroidUpdate update=AndroidReleaseDiscovery.discover((source,id,trace)->release(HASH),(source,stage,value)->{});
        assertEquals(42,update.assetId);
        assertEquals(43,update.manifestAssetId);
        assertEquals(COMMIT,AndroidReleaseDiscovery.provenance(update,(source,id,trace)->{
            if(source==RELEASE_JSON)throw new IOException("unavailable");
            assertEquals(ASSET_JSON,source);
            assertEquals(43,id);
            return manifest();
        },(source,stage,value)->{}));
        assertEquals(3,AndroidReleaseDiscovery.exceptionCode(new javax.net.ssl.SSLException("secret")));
        String description=DiagnosticLog.describe("UPDATE_RELEASE_API_EXCEPTION",3);
        assertTrue(description.contains("TLS"));
        assertFalse(description.contains("secret"));
    }
}
