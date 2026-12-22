package com.evohime.android;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Resolves the stable Android release through independently reachable metadata routes. */
final class AndroidReleaseDiscovery {
    static final String API="https://api.github.com/repos/rkfsociety/EvoHime/releases/tags/android-latest";
    static final String MANIFEST="https://github.com/rkfsociety/EvoHime/releases/download/android-latest/latest.json";
    private static final String ASSETS="https://api.github.com/repos/rkfsociety/EvoHime/releases/assets/";
    enum Source { RELEASE_API, RELEASE_JSON, ASSET_JSON }
    enum Stage { HTTP, REDIRECT, EXCEPTION, INVALID, FALLBACK, OK, DURATION_MS }
    interface Trace {
        void event(Source source,Stage stage,long value);
        default void failure(Source source,Exception error){
            event(source,Stage.EXCEPTION,exceptionCode(error));
        }
    }
    interface Reader {
        String read(Source source,long assetId,Trace trace) throws Exception;
    }
    private AndroidReleaseDiscovery() {}

    static int exceptionCode(Exception error){
        if(error instanceof java.net.SocketTimeoutException)return 1;
        if(error instanceof java.net.UnknownHostException)return 2;
        if(error instanceof javax.net.ssl.SSLException)return 3;
        if(error instanceof JSONException)return 4;
        if(error instanceof IOException)return 5;
        return 6;
    }
    static Trace diagnostics(){
        return new Trace(){
            public void event(Source source,Stage stage,long value){DiagnosticLog.updateEvent(source,stage,value);}
            public void failure(Source source,Exception error){
                Trace.super.failure(source,error);
                DiagnosticLog.recordException(error);
            }
        };
    }
    static boolean allowedMetadataUrl(URL url,boolean api){
        if(!"https".equalsIgnoreCase(url.getProtocol())||url.getUserInfo()!=null
            ||(url.getPort()!=-1&&url.getPort()!=443))return false;
        return VerifiedAndroidUpdate.allowed(url)||(api&&"api.github.com".equalsIgnoreCase(url.getHost()));
    }
    static String fetch(Source source,long assetId,Trace trace) throws IOException {
        String address=source==Source.RELEASE_API?API:source==Source.RELEASE_JSON?MANIFEST:
            assetId>0?ASSETS+assetId:null;
        if(address==null)throw new IOException("Missing metadata asset ID");
        boolean api=source!=Source.RELEASE_JSON;
        URL url=new URL(AndroidUpdate.freshUrl(address,System.nanoTime()));
        for(int redirects=0;redirects<=5;redirects++){
            if(!allowedMetadataUrl(url,api))throw new IOException("Untrusted metadata destination");
            HttpURLConnection conn=(HttpURLConnection)url.openConnection();
            conn.setInstanceFollowRedirects(false);
            conn.setConnectTimeout(12000);conn.setReadTimeout(15000);conn.setUseCaches(false);
            conn.setRequestProperty("User-Agent","EvoHime-Android/"+BuildConfig.VERSION_NAME);
            conn.setRequestProperty("Cache-Control","no-cache, no-store, max-age=0");
            conn.setRequestProperty("Pragma","no-cache");
            conn.setRequestProperty("Accept",source==Source.RELEASE_API?"application/vnd.github+json":
                source==Source.ASSET_JSON&&"api.github.com".equalsIgnoreCase(url.getHost())
                    ?"application/octet-stream":"application/json");
            if(source==Source.RELEASE_API)conn.setRequestProperty("X-GitHub-Api-Version","2022-11-28");
            try{
                int status=conn.getResponseCode();
                trace.event(source,Stage.HTTP,status);
                if(status==301||status==302||status==303||status==307||status==308){
                    trace.event(source,Stage.REDIRECT,redirects+1);
                    String location=conn.getHeaderField("Location");
                    if(location==null)throw new IOException("Missing metadata redirect");
                    url=new URL(url,location);
                    continue;
                }
                if(status!=200)throw new IOException("Metadata HTTP "+status);
                int max=source==Source.RELEASE_API?1024*1024:16384;
                try(InputStream in=conn.getInputStream();ByteArrayOutputStream out=new ByteArrayOutputStream()){
                    byte[] buffer=new byte[4096];int n;
                    while((n=in.read(buffer))!=-1){
                        if(out.size()+n>max)throw new IOException("Metadata too large");
                        out.write(buffer,0,n);
                    }
                    return out.toString("UTF-8");
                }
            }finally{conn.disconnect();}
        }
        throw new IOException("Too many metadata redirects");
    }
    private static JSONObject read(Reader reader,Source source,long id,Trace trace) throws Exception {
        String text=reader.read(source,id,trace);
        try{return new JSONObject(text);}
        catch(JSONException error){trace.event(source,Stage.INVALID,1);throw error;}
    }
    private static long manifestId(JSONObject release) throws JSONException {
        JSONArray assets=release.getJSONArray("assets");
        for(int i=0;i<assets.length();i++){
            JSONObject asset=assets.getJSONObject(i);
            if("latest.json".equals(asset.optString("name")))return asset.optLong("id",0);
        }
        return 0;
    }
    static AndroidUpdate release(JSONObject release) throws Exception {
        if(release.optBoolean("draft")||release.optBoolean("prerelease")
            ||!"android-latest".equals(release.getString("tag_name")))
            throw new IOException("Invalid release");
        String title=release.getString("name"),prefix="EvoHime Android ";
        if(!title.startsWith(prefix))throw new IOException("Invalid release title");
        JSONArray assets=release.getJSONArray("assets");
        for(int i=0;i<assets.length();i++){
            JSONObject asset=assets.getJSONObject(i);
            if("EvoHime-Android.apk".equals(asset.optString("name")))
                return new AndroidUpdate(title.substring(prefix.length()),asset.getLong("size"),
                    asset.getString("digest"),asset.optLong("id",0),manifestId(release));
        }
        throw new IOException("Missing APK");
    }
    private static JSONObject manifest(Reader reader,Source source,long id,Trace trace) throws Exception {
        JSONObject json=read(reader,source,id,trace);
        if(!json.optString("source_commit").matches("[0-9a-fA-F]{40}")){
            trace.event(source,Stage.INVALID,1);
            throw new IOException("Invalid release commit");
        }
        return json;
    }
    private static AndroidUpdate fromManifest(JSONObject json,long manifestId) throws Exception {
        return new AndroidUpdate(json.getString("version"),json.getLong("size"),json.getString("digest"),0,manifestId);
    }
    static AndroidUpdate discover(Reader reader,Trace trace) throws IOException {
        long id=0;
        long start=System.nanoTime();
        try{
            JSONObject json=read(reader,Source.RELEASE_API,0,trace);
            // Retain the manifest asset ID even if the APK metadata is incomplete.
            id=manifestId(json);
            AndroidUpdate update;
            try{update=release(json);}
            catch(Exception invalid){trace.event(Source.RELEASE_API,Stage.INVALID,1);throw invalid;}
            trace.event(Source.RELEASE_API,Stage.OK,1);
            return update;
        }catch(Exception error){trace.failure(Source.RELEASE_API,error);}
        finally{trace.event(Source.RELEASE_API,Stage.DURATION_MS,(System.nanoTime()-start)/1000000);}
        Source[] fallbacks=id>0?new Source[]{Source.RELEASE_JSON,Source.ASSET_JSON}:new Source[]{Source.RELEASE_JSON};
        for(Source source:fallbacks){
            trace.event(source,Stage.FALLBACK,1);
            start=System.nanoTime();
            try{
                AndroidUpdate update=fromManifest(manifest(reader,source,id,trace),id);
                trace.event(source,Stage.OK,1);
                return update;
            }catch(Exception error){trace.failure(source,error);}
            finally{trace.event(source,Stage.DURATION_MS,(System.nanoTime()-start)/1000000);}
        }
        throw new IOException("All release metadata routes failed");
    }
    static String provenance(AndroidUpdate expected,Reader reader,Trace trace) throws IOException {
        long id=expected.manifestAssetId;
        for(Source source:new Source[]{Source.RELEASE_JSON,Source.ASSET_JSON}){
            if(source==Source.ASSET_JSON){
                if(id<=0){
                    try{id=manifestId(read(reader,Source.RELEASE_API,0,trace));}
                    catch(Exception error){trace.failure(Source.RELEASE_API,error);}
                }
                if(id<=0)break;
                trace.event(source,Stage.FALLBACK,1);
            }
            try{
                JSONObject json=manifest(reader,source,id,trace);
                AndroidUpdate actual=fromManifest(json,id);
                if(!expected.version.equals(actual.version)||expected.size!=actual.size
                    ||!expected.digest.equalsIgnoreCase(actual.digest))throw new IOException("Release metadata mismatch");
                trace.event(source,Stage.OK,1);
                return json.getString("source_commit");
            }catch(Exception error){trace.failure(source,error);}
        }
        throw new IOException("Release provenance unavailable or mismatched");
    }
}
