package com.evohime.android;

import android.content.Context;
import android.content.SharedPreferences;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;

/** Same-process owner of selected, named platform-keystore credentials. No network calls. */
final class ProviderKeys {
    static final class CredentialRef {
        final RouterProvider provider;
        final String id,revision;
        CredentialRef(RouterProvider provider,String id,String revision){this.provider=provider;this.id=id;this.revision=revision;}
    }
    private static boolean unavailable;
    private static final class AndroidStore implements ProviderKeyRegistry.Store {
        private final SharedPreferences secrets,legacy;
        AndroidStore(Context context){
            Context app=context.getApplicationContext();
            secrets=app.getSharedPreferences("provider_secret",Context.MODE_PRIVATE);
            legacy=app.getSharedPreferences("literouter_keys",Context.MODE_PRIVATE);
        }
        @Override public Map<String,?> values(){
            if(unavailable)throw new IllegalStateException("Credential registry unavailable");
            return secrets.getAll();
        }
        @Override public Map<String,?> legacyLiteRouter(){return legacy.getAll();}
        @Override public boolean commit(Map<String,String> put,Set<String> remove){
            Map<String,?> before=values();
            SharedPreferences.Editor edit=secrets.edit();
            for(String key:remove)edit.remove(key);
            for(Map.Entry<String,String> entry:put.entrySet())edit.putString(entry.getKey(),entry.getValue());
            if(edit.commit())return true;
            // Android may update its in-memory map before a failed disk write.
            // Restore only the touched keys, and fail closed for this process
            // if even that rollback cannot be durably acknowledged.
            SharedPreferences.Editor rollback=secrets.edit();
            Set<String> touched=new HashSet<>(put.keySet());touched.addAll(remove);
            for(String key:touched){
                Object prior=before.get(key);
                if(prior instanceof String)rollback.putString(key,(String)prior);
                else if(prior==null)rollback.remove(key);
                else{unavailable=true;return false;}
            }
            if(!rollback.commit())unavailable=true;
            return false;
        }
    }
    private ProviderKeys(){}
    static synchronized ProviderKeyRegistry.Snapshot snapshot(Context context,RouterProvider provider){
        return ProviderKeyRegistry.snapshot(new AndroidStore(context),provider);
    }
    static synchronized CredentialRef capture(Context context,RouterProvider provider){
        try{
            ProviderKeyRegistry.Entry entry=snapshot(context,provider).active();
            if(entry==null||entry.revision.isEmpty())return null;
            return new CredentialRef(provider,entry.id,entry.revision);
        }catch(RuntimeException unavailable){return null;}
    }
    static synchronized boolean current(Context context,CredentialRef ref){
        if(ref==null)return false;
        CredentialRef now=capture(context,ref.provider);
        return now!=null&&now.id.equals(ref.id)&&now.revision.equals(ref.revision);
    }
    static synchronized String loadExact(Context context,CredentialRef ref)throws Exception{
        if(ref==null)throw new IllegalStateException("No active credential");
        AndroidStore store=new AndroidStore(context);
        String encoded=ProviderKeyRegistry.ciphertext(store,ref.provider,ref.id,ref.revision,true);
        return ProviderSecret.unseal(ref.provider,encoded);
    }
    static synchronized boolean saved(Context context,RouterProvider provider){return capture(context,provider)!=null;}
    static synchronized String add(Context context,RouterProvider provider,String name,String value)throws Exception{
        AndroidStore store=new AndroidStore(context);
        ProviderKeyRegistry.Snapshot state=ProviderKeyRegistry.snapshot(store,provider);
        String normalized=ProviderKeyRegistry.normalizeName(name);
        if(normalized==null||normalized.isEmpty())throw new IllegalArgumentException("Invalid key name");
        String sealed=ProviderSecret.seal(provider,value,state.entries.isEmpty());
        return ProviderKeyRegistry.add(store,provider,normalized,sealed);
    }
    static synchronized void select(Context context,RouterProvider provider,String id,String expectedRevision,String expectedSelected){
        ProviderKeyRegistry.select(new AndroidStore(context),provider,id,expectedSelected,expectedRevision);
    }
    static synchronized void update(Context context,RouterProvider provider,String id,String expectedRevision,String expectedSelected,String name,String replacement)throws Exception{
        AndroidStore store=new AndroidStore(context);
        ProviderKeyRegistry.Snapshot state=ProviderKeyRegistry.snapshot(store,provider);
        if(!state.selected.equals(expectedSelected))throw new IllegalStateException("Credential selection changed");
        ProviderKeyRegistry.Entry entry=state.entry(id);
        if(entry==null||!entry.revision.equals(expectedRevision)||ProviderKeyRegistry.normalizeName(name)==null)
            throw new IllegalStateException("Credential changed");
        String sealed=replacement==null||replacement.isEmpty()?null:ProviderSecret.seal(provider,replacement,false);
        ProviderKeyRegistry.update(store,provider,id,expectedRevision,name,sealed);
    }
    static synchronized void remove(Context context,RouterProvider provider,String id,String expectedRevision,String expectedSelected){
        AndroidStore store=new AndroidStore(context);
        if(!ProviderKeyRegistry.snapshot(store,provider).selected.equals(expectedSelected))
            throw new IllegalStateException("Credential selection changed");
        ProviderKeyRegistry.remove(store,provider,id,expectedRevision);
    }
}
