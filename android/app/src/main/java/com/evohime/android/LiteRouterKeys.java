package com.evohime.android;

import android.content.Context;
import java.util.ArrayList;

/** Compatibility facade for LiteRouter-specific quota/account presentation only. */
final class LiteRouterKeys {
    private static final RouterProvider PROVIDER=RouterProvider.LITEROUTER;
    static String normalizeName(String value){return ProviderKeyRegistry.normalizeName(value);}
    static boolean validSlot(String slot){return ProviderKeyRegistry.validSlot(PROVIDER,slot);}
    static String selected(Context context){ProviderKeys.CredentialRef ref=ProviderKeys.capture(context,PROVIDER);return ref==null?"":ref.id;}
    static ArrayList<String> list(Context context){
        ArrayList<String> ids=new ArrayList<>();
        try{for(ProviderKeyRegistry.Entry e:ProviderKeys.snapshot(context,PROVIDER).entries)ids.add(e.id);}catch(RuntimeException ignored){}
        return ids;
    }
    static String name(Context context,String slot){
        try{ProviderKeyRegistry.Entry e=ProviderKeys.snapshot(context,PROVIDER).entry(slot);return e==null?"":e.name;}catch(RuntimeException ignored){return "";}
    }
    static String displayName(String name,String slot,int index){return displayName(name,slot,index,false);}
    static String displayName(String name,String slot,int index,boolean english){
        String normalized=normalizeName(name);
        if(normalized!=null&&!normalized.isEmpty())return normalized;
        return ProviderKeyRegistry.primary(PROVIDER).equals(slot)?(english?"Primary key":"Основной ключ"):(english?"Key ":"Ключ ")+(index+1);
    }
    static String revision(Context context,String slot){
        try{ProviderKeyRegistry.Entry e=ProviderKeys.snapshot(context,PROVIDER).entry(slot);return e==null?"":e.revision;}catch(RuntimeException ignored){return "";}
    }
    static boolean currentRequest(int request,int current,String slot,String revision,String selected,String savedRevision){
        return request==current&&slot.equals(selected)&&!revision.isEmpty()&&revision.equals(savedRevision);
    }
    static boolean saved(Context context){return ProviderKeys.saved(context,PROVIDER);}
    private LiteRouterKeys(){}
}
