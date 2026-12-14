package com.evohime.android;

import android.content.Context;
import org.json.JSONObject;

/** Account credentials are independent of project repository bindings. */
final class GithubAccount {
    private static final String ALIAS="evohime.github.account", SLOT="github_account_v1";
    private static final Object REFRESH_LOCK=new Object();
    final String session,token,scope;
    private final GithubDeviceLogin.Tokens tokens;
    private GithubAccount(String session,GithubDeviceLogin.Tokens tokens,String scope){
        this.session=session;this.tokens=tokens;this.token=tokens.access;this.scope=scope;
    }
    static synchronized GithubAccount load(Context context) throws Exception {
        String raw=ProviderSecret.loadValue(context,ALIAS,SLOT);
        if(raw.isEmpty())return null;
        JSONObject data=new JSONObject(raw);
        return new GithubAccount(data.getString("session"),new GithubDeviceLogin.Tokens(
            data.getString("token"),data.optString("refresh_token",""),data.optLong("expires_at",0),
            data.optLong("refresh_expires_at",0)),data.getJSONObject("scope").toString());
    }
    String scopeFor(String repository,String branch)throws Exception{
        JSONObject identity=new JSONObject(scope);
        JSONObject result=new JSONObject().put("login",identity.getString("login")).put("id",identity.getLong("id"));
        if(!repository.isEmpty())result.put("repository",repository).put("branch",branch);
        return result.toString();
    }
    static synchronized GithubAccount requireSession(Context context,String session) throws Exception {
        GithubAccount result=load(context);
        if(result==null||!result.session.equals(session))throw new IllegalStateException("GitHub account changed");
        return result;
    }
    /** Called only by background chat/publication workers. Never holds the storage lock during HTTP. */
    static GithubAccount require(Context context,String session) throws Exception {
        synchronized(REFRESH_LOCK){
            GithubAccount current=requireSession(context,session);
            long now=System.currentTimeMillis();
            if(!current.tokens.needsRefresh(now))return current;
            if(!current.tokens.canRefresh(now))throw new GithubDeviceLogin.ReauthRequired();
            GithubDeviceLogin.Tokens rotated=GithubDeviceLogin.refresh(BuildConfig.GITHUB_OAUTH_CLIENT_ID,current.tokens.refresh);
            synchronized(GithubAccount.class){
                GithubAccount latest=requireSession(context,session);
                if(!latest.token.equals(current.token))throw new IllegalStateException("GitHub account changed");
                return persist(context,session,rotated,new JSONObject(latest.scope));
            }
        }
    }
    static synchronized GithubAccount save(Context context,String token,JSONObject scope) throws Exception {
        return save(context,new GithubDeviceLogin.Tokens(token,"",0,0),scope);
    }
    static synchronized GithubAccount save(Context context,GithubDeviceLogin.Tokens tokens,JSONObject scope) throws Exception {
        return persist(context,java.util.UUID.randomUUID().toString(),tokens,scope);
    }
    private static GithubAccount persist(Context context,String session,GithubDeviceLogin.Tokens tokens,JSONObject scope)throws Exception{
        ProviderSecret.saveValue(context,ALIAS,SLOT,new JSONObject().put("session",session).put("token",tokens.access)
            .put("refresh_token",tokens.refresh).put("expires_at",tokens.expiresAt)
            .put("refresh_expires_at",tokens.refreshExpiresAt).put("scope",scope).toString());
        return new GithubAccount(session,tokens,scope.toString());
    }
    static synchronized void disconnect(Context context) throws Exception {ProviderSecret.removeValue(context,SLOT);}
}
