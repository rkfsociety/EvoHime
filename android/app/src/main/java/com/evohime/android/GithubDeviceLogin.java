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
    static final String OAUTH_SCOPES="repo workflow";
    private static final String GRANT="urn:ietf:params:oauth:grant-type:device_code";
    private static final int LIMIT=32768;
    private final String clientId;
    private final AtomicBoolean cancelled=new AtomicBoolean();
    GithubDeviceLogin(String clientId){this.clientId=clientId;}
    void cancel(){cancelled.set(true);}
    boolean cancelled(){return cancelled.get();}
    static boolean configured(String id){return id!=null&&id.matches("[A-Za-z0-9_]{10,100}");}
    interface CodeListener {void show(String code);}
    /** Token pair is private to the credential store; never pass refresh tokens to native tools. */
    static final class Tokens {
        final String access, refresh;
        final long expiresAt, refreshExpiresAt;
        Tokens(String access,String refresh,long expiresAt,long refreshExpiresAt) {
            this.access=access;this.refresh=refresh;this.expiresAt=expiresAt;this.refreshExpiresAt=refreshExpiresAt;
        }
        boolean needsRefresh(long now){return expiresAt>0&&expiresAt-now<=300000L;}
        boolean canRefresh(long now){return !refresh.isEmpty()&&refreshExpiresAt>now;}
        static long deadline(long now,long seconds)throws IOException{
            if(seconds<=0||seconds>366L*86400L||now<0||now>Long.MAX_VALUE-seconds*1000L)
                throw new IOException("github_invalid_token_expiry");
            return now+seconds*1000L;
        }
        static Tokens parse(JSONObject data,long now)throws Exception{
            String access=data.getString("access_token"),refresh=data.optString("refresh_token","");
            if(!access.matches("(gho_|ghu_)[A-Za-z0-9_]{16,500}"))throw new IOException("github_invalid_token");
            if(refresh.isEmpty()&&!data.has("expires_in")&&!data.has("refresh_token_expires_in"))
                return new Tokens(access,"",0,0);
            if(!refresh.matches("ghr_[A-Za-z0-9_]{16,500}"))throw new IOException("github_invalid_refresh_token");
            return new Tokens(access,refresh,deadline(now,data.getLong("expires_in")),
                deadline(now,data.getLong("refresh_token_expires_in")));
        }
    }
    static final class ReauthRequired extends IOException {
        ReauthRequired(){super("github_reauth_required");}
    }
    static Tokens refresh(String clientId,String refreshToken)throws Exception{
        if(!configured(clientId)||!refreshToken.matches("ghr_[A-Za-z0-9_]{16,500}"))throw new ReauthRequired();
        GithubDeviceLogin request=new GithubDeviceLogin(clientId);
        JSONObject data=request.post("/login/oauth/access_token","client_id="+encode(clientId)
            +"&grant_type=refresh_token&refresh_token="+encode(refreshToken));
        if("bad_refresh_token".equals(data.optString("error")))throw new ReauthRequired();
        if(data.has("error"))throw new IOException("github_refresh_failed");
        Tokens tokens=Tokens.parse(data,System.currentTimeMillis());
        if(tokens.refresh.isEmpty())throw new IOException("github_invalid_refresh_token");
        return tokens;
    }
    Tokens login(CodeListener listener) throws Exception {
        if(!configured(clientId))throw new IOException("github_oauth_not_configured");
        // OAuth Apps need workflow scope to create/update Actions files.
        // GitHub App permissions are still configured at registration.
        JSONObject start=post("/login/device/code","client_id="+encode(clientId)+"&scope="+encode(OAUTH_SCOPES));
        if(start.has("error"))throw oauthError(start.optString("error"));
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
                return Tokens.parse(response,System.currentTimeMillis());
            }
            String error=response.optString("error");
            if("authorization_pending".equals(error))continue;
            if("slow_down".equals(error)){interval=Math.max(interval+5,response.optInt("interval",interval+5));if(interval>120)break;continue;}
            if("access_denied".equals(error))throw new IOException("github_access_denied");
            if("expired_token".equals(error))break;
            throw oauthError(error);
        }
        throw new IOException(cancelled()?"github_cancelled":"github_code_expired");
    }
    private static IOException oauthError(String error){
        if("device_flow_disabled".equals(error)||"incorrect_client_credentials".equals(error))
            return new IOException("github_oauth_configuration");
        return new IOException("github_oauth_failed");
    }
    static String loginError(Exception error){
        String code=error.getMessage();
        if("github_oauth_configuration".equals(code))return "GitHub: проверьте настройки OAuth приложения";
        if("github_code_expired".equals(code))return "Код истёк. Начните вход заново.";
        if("github_access_denied".equals(code)||"github_cancelled".equals(code))return "Вход отменён";
        return "Вход не завершён. Проверьте соединение и попробуйте ещё раз.";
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
            int status=c.getResponseCode();
            if(status!=200&&status!=400&&status!=401&&status!=403)throw new IOException("github_oauth_http_error");
            InputStream body=status==200?c.getInputStream():c.getErrorStream();
            if(body==null)throw new IOException("github_oauth_http_error");
            try(InputStream in=body;ByteArrayOutputStream out=new ByteArrayOutputStream()){
                byte[] buffer=new byte[2048];int n;
                while((n=in.read(buffer))!=-1){if(out.size()+n>LIMIT)throw new IOException("github_oauth_response_too_large");out.write(buffer,0,n);}
                JSONObject response=new JSONObject(new String(out.toByteArray(),StandardCharsets.UTF_8));
                if(status!=200&&(!response.has("error")||response.has("access_token")))throw new IOException("github_oauth_http_error");
                return response;
            }
        }finally{c.disconnect();}
    }
}
