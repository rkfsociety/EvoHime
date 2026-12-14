package com.evohime.android;

import android.os.SystemClock;
import org.json.JSONObject;
import java.io.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import javax.net.ssl.HttpsURLConnection;
import java.util.concurrent.atomic.AtomicBoolean;

/** Bounded OAuth device grant with fixed GitHub HTTPS endpoints. */
final class GithubDeviceLogin {
    static final String VERIFY_URL="https://github.com/login/device";
    private static final String GRANT="urn:ietf:params:oauth:grant-type:device_code";
    private static final int LIMIT=32768;
    private final String clientId;
    private final AtomicBoolean cancelled=new AtomicBoolean();
    GithubDeviceLogin(String clientId){this.clientId=clientId;}
    void cancel(){cancelled.set(true);}
    boolean cancelled(){return cancelled.get();}
    static boolean configured(String id){return id!=null&&id.matches("[A-Za-z0-9_]{10,100}");}
    interface CodeListener {void show(String code);}
    String login(CodeListener listener) throws Exception {
        if(!configured(clientId))throw new IOException("github_oauth_not_configured");
        // OAuth App scopes for repo access. GitHub App permissions are configured at registration.
        JSONObject start=post("/login/device/code","client_id="+encode(clientId)+"&scope=repo");
        String device=start.getString("device_code"),code=start.getString("user_code");
        if(device.isEmpty()||device.length()>1024||!validCode(code)||!VERIFY_URL.equals(start.getString("verification_uri")))
            throw new IOException("github_invalid_device_response");
        int expires=start.getInt("expires_in"),interval=start.getInt("interval");
        if(expires<1||expires>1800||interval<1||interval>60)throw new IOException("github_invalid_device_response");
        long deadline=SystemClock.elapsedRealtime()+expires*1000L;
        listener.show(code);
        while(!cancelled()&&SystemClock.elapsedRealtime()<deadline){
            long next=SystemClock.elapsedRealtime()+interval*1000L;
            while(!cancelled()&&SystemClock.elapsedRealtime()<next&&SystemClock.elapsedRealtime()<deadline)
                Thread.sleep(Math.min(200L,Math.max(1L,next-SystemClock.elapsedRealtime())));
            if(cancelled()||SystemClock.elapsedRealtime()>=deadline)break;
            JSONObject response=post("/login/oauth/access_token","client_id="+encode(clientId)+"&device_code="+encode(device)+"&grant_type="+encode(GRANT));
            String token=response.optString("access_token","");
            if(!token.isEmpty()){
                if(cancelled())throw new IOException("github_cancelled");
                if(!token.matches("(gho_|ghu_|ghp_|github_pat_)[A-Za-z0-9_]{16,500}"))throw new IOException("github_invalid_token");
                return token;
            }
            String error=response.optString("error");
            if("authorization_pending".equals(error))continue;
            if("slow_down".equals(error)){interval=Math.max(interval+5,response.optInt("interval",interval+5));if(interval>120)break;continue;}
            if("access_denied".equals(error))throw new IOException("github_access_denied");
            if("expired_token".equals(error))break;
            throw new IOException("github_oauth_failed");
        }
        throw new IOException(cancelled()?"github_cancelled":"github_code_expired");
    }
    static boolean validCode(String value){return value!=null&&value.matches("[A-Z0-9]{4}-[A-Z0-9]{4}");}
    private static String encode(String v)throws UnsupportedEncodingException{return URLEncoder.encode(v,"UTF-8");}
    private JSONObject post(String path,String form)throws Exception{
        if(cancelled())throw new IOException("github_cancelled");
        HttpsURLConnection c=(HttpsURLConnection)new URL("https://github.com"+path).openConnection(java.net.Proxy.NO_PROXY);
        try{
            c.setInstanceFollowRedirects(false);c.setConnectTimeout(15000);c.setReadTimeout(15000);
            c.setRequestMethod("POST");c.setDoOutput(true);c.setUseCaches(false);
            c.setRequestProperty("Accept","application/json");
            c.setRequestProperty("Content-Type","application/x-www-form-urlencoded");
            byte[] data=form.getBytes(StandardCharsets.UTF_8);c.setFixedLengthStreamingMode(data.length);
            try(OutputStream out=c.getOutputStream()){out.write(data);}
            if(c.getResponseCode()!=200)throw new IOException("github_oauth_http_error");
            try(InputStream in=c.getInputStream();ByteArrayOutputStream out=new ByteArrayOutputStream()){
                byte[] buffer=new byte[2048];int n;
                while((n=in.read(buffer))!=-1){if(out.size()+n>LIMIT)throw new IOException("github_oauth_response_too_large");out.write(buffer,0,n);}
                return new JSONObject(new String(out.toByteArray(),StandardCharsets.UTF_8));
            }
        }finally{c.disconnect();}
    }
}
