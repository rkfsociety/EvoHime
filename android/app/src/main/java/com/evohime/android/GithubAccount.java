package com.evohime.android;

import android.content.Context;
import org.json.JSONObject;

/** One explicitly selected repository/branch. Credentials share the existing Keystore adapter. */
final class GithubAccount {
    private static final String ALIAS="evohime.github.account", SLOT="github_account_v1";
    final String session,token,scope;
    private GithubAccount(String session,String token,String scope){this.session=session;this.token=token;this.scope=scope;}
    static synchronized GithubAccount load(Context context) throws Exception {
        String raw=ProviderSecret.loadValue(context,ALIAS,SLOT);
        if(raw.isEmpty())return null;
        JSONObject data=new JSONObject(raw);
        return new GithubAccount(data.getString("session"),data.getString("token"),data.getJSONObject("scope").toString());
    }
    static synchronized GithubAccount require(Context context,String session) throws Exception {
        GithubAccount result=load(context);
        if(result==null||!result.session.equals(session))throw new IllegalStateException("GitHub account changed");
        return result;
    }
    static synchronized GithubAccount save(Context context,String token,JSONObject scope) throws Exception {
        String session=java.util.UUID.randomUUID().toString();
        ProviderSecret.saveValue(context,ALIAS,SLOT,new JSONObject().put("session",session).put("token",token).put("scope",scope).toString());
        return new GithubAccount(session,token,scope.toString());
    }
    static synchronized void disconnect(Context context) throws Exception {ProviderSecret.removeValue(context,SLOT);}
}
