package com.evohime.android;

import android.content.Context;
import android.content.SharedPreferences;
import java.util.ArrayList;
import java.util.LinkedHashSet;
import java.util.Set;

/** Named references to credentials stored separately in Android Keystore. */
final class LiteRouterKeys {
    private static final String ALIAS="evohime.literouter";
    private static final String DEFAULT="key";
    private static final String PREFS="literouter_keys";
    private static final int MAX_NAME=80;
    private static SharedPreferences prefs(Context c){return c.getSharedPreferences(PREFS,0);}
    private static SharedPreferences secrets(Context c){return c.getSharedPreferences("provider_secret",0);}

    /** Normalizes a user-visible key name; null means invalid or too long. */
    static String normalizeName(String value){
        if(value==null)return "";
        String trimmed=value.trim();
        if(trimmed.length()>MAX_NAME)return null;
        for(int i=0;i<trimmed.length();i++){
            char ch=trimmed.charAt(i);
            if(ch<0x20||ch==0x7f)return null;
        }
        return trimmed;
    }

    static boolean validSlot(String slot){
        return slot!=null&&slot.matches("[A-Za-z0-9_-]{1,64}");
    }

    static String selected(Context c){
        String selected=prefs(c).getString("selected",DEFAULT);
        if(list(c).contains(selected))return selected;
        ArrayList<String> slots=list(c);
        return slots.isEmpty()?DEFAULT:slots.get(0);
    }

    static ArrayList<String> list(Context c){
        ArrayList<String> result=new ArrayList<>();
        SharedPreferences secretStore=secrets(c);
        if(secretStore.contains(DEFAULT))result.add(DEFAULT);
        Set<String> seen=new LinkedHashSet<>();
        seen.add(DEFAULT);
        String extra=prefs(c).getString("slots","");
        if(extra!=null){
            for(String slot:extra.split(",")){
                if(!validSlot(slot)||!seen.add(slot))continue;
                if(secretStore.contains(slot))result.add(slot);
            }
        }
        return result;
    }

    static String name(Context c,String slot){
        if(!validSlot(slot))return "";
        String value=prefs(c).getString("name_"+slot,"");
        String normalized=normalizeName(value);
        return normalized==null?"":normalized;
    }

    static String displayName(String name,String slot,int index){
        return displayName(name,slot,index,false);
    }

    static String displayName(String name,String slot,int index,boolean english){
        String normalized=normalizeName(name);
        if(normalized!=null&&!normalized.isEmpty())return normalized;
        return DEFAULT.equals(slot)?(english?"Primary key":"Основной ключ"):(english?"Key ":"Ключ ")+(index+1);
    }

    static void select(Context c,String slot){
        if(!list(c).contains(slot))return;
        prefs(c).edit().putString("selected",slot).apply();
    }

    static synchronized String add(Context c,String name,String value)throws Exception{
        String normalized=normalizeName(name);
        if(normalized==null||normalized.isEmpty())throw new IllegalArgumentException("Invalid key name");
        String slot="lr_"+java.util.UUID.randomUUID();
        ProviderSecret.saveValue(c,ALIAS,slot,value);
        String old=prefs(c).getString("slots","");
        SharedPreferences.Editor edit=prefs(c).edit().putString("slots",old==null||old.isEmpty()?slot:old+","+slot)
            .putString("name_"+slot,normalized).putString("selected",slot);
        if(!edit.commit()){
            ProviderSecret.removeValue(c,slot);
            throw new java.io.IOException("Save failed");
        }
        return slot;
    }

    static synchronized boolean rename(Context c,String slot,String name){
        if(!validSlot(slot)||!list(c).contains(slot))return false;
        String normalized=normalizeName(name);
        if(normalized==null)return false;
        SharedPreferences.Editor edit=prefs(c).edit();
        if(normalized.isEmpty())edit.remove("name_"+slot);
        else edit.putString("name_"+slot,normalized);
        return edit.commit();
    }

    /** Updates only the requested named credential; a blank value preserves the existing secret. */
    static synchronized boolean update(Context c,String slot,String name,String value)throws Exception{
        if(!validSlot(slot)||!list(c).contains(slot)||normalizeName(name)==null)return false;
        if(value!=null&&!value.isEmpty())ProviderSecret.saveValue(c,ALIAS,slot,value);
        return rename(c,slot,name);
    }

    static synchronized boolean remove(Context c,String slot)throws Exception{
        if(!validSlot(slot)||!list(c).contains(slot))return false;
        ProviderSecret.removeValue(c,slot);
        ArrayList<String> remaining=list(c);
        ArrayList<String> kept=new ArrayList<>();
        for(String item:remaining)if(!item.equals(slot)&&!item.equals(DEFAULT))kept.add(item);
        StringBuilder joined=new StringBuilder();
        for(String item:kept){
            if(joined.length()>0)joined.append(',');
            joined.append(item);
        }
        String current=selected(c);
        String next=current;
        if(current==null||current.equals(slot)){
            if(!remaining.isEmpty())next=remaining.get(0);
            else if(secrets(c).contains(DEFAULT))next=DEFAULT;
            else next=DEFAULT;
        }
        boolean committed=prefs(c).edit().putString("slots",joined.toString())
            .remove("name_"+slot).putString("selected",next).commit();
        if(!committed)throw new java.io.IOException("Remove failed");
        return true;
    }

    static String load(Context c)throws Exception{
        return load(c,selected(c));
    }

    /** Capture the selected slot before asynchronous work; never silently follow a changed selection. */
    static String load(Context c,String slot)throws Exception{
        if(!validSlot(slot))throw new IllegalArgumentException("Invalid key slot");
        return ProviderSecret.loadValue(c,ALIAS,slot);
    }

    /** AES-GCM uses a fresh public IV on every save. Keep only the IV as the revision,
     * never the encrypted payload or decrypted secret in UI state. */
    static String revision(Context c,String slot){
        if(!validSlot(slot))return "";
        String encoded=secrets(c).getString(slot,"");
        if(encoded==null)return "";
        int separator=encoded.indexOf(':');
        return separator>0?encoded.substring(0,separator):"";
    }

    static boolean currentRequest(int request,int current,String slot,String revision,String selected,String savedRevision){
        return request==current&&slot.equals(selected)&&!revision.isEmpty()&&revision.equals(savedRevision);
    }

    static void saveSelected(Context c,String value)throws Exception{
        ProviderSecret.saveValue(c,ALIAS,selected(c),value);
    }

    static boolean saved(Context c){return list(c).contains(selected(c));}

    private LiteRouterKeys(){}
}
