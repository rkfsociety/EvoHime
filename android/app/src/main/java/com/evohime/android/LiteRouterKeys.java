package com.evohime.android;

import android.content.Context;
import java.util.ArrayList;
import java.util.UUID;

/** References to credentials stored separately in Android Keystore. */
final class LiteRouterKeys {
    private static final String ALIAS="evohime.literouter";
    private static final String DEFAULT="key";
    private static android.content.SharedPreferences prefs(Context c){return c.getSharedPreferences("literouter_keys",0);}
    static String selected(Context c){return prefs(c).getString("selected",DEFAULT);}
    static ArrayList<String> list(Context c){
        ArrayList<String> result=new ArrayList<>();
        if(c.getSharedPreferences("provider_secret",0).contains(DEFAULT))result.add(DEFAULT);
        String extra=prefs(c).getString("slots","");
        for(String slot:extra.split(","))if(!slot.isEmpty())result.add(slot);
        return result;
    }
    static void select(Context c,String slot){
        if(list(c).contains(slot))prefs(c).edit().putString("selected",slot).apply();
    }
    static synchronized void add(Context c,String value)throws Exception{
        String slot="lr_"+UUID.randomUUID();
        ProviderSecret.saveValue(c,ALIAS,slot,value);
        String old=prefs(c).getString("slots","");
        if(!prefs(c).edit().putString("slots",old.isEmpty()?slot:old+","+slot).putString("selected",slot).commit()){
            ProviderSecret.removeValue(c,slot);
            throw new java.io.IOException("Save failed");
        }
    }
    static String load(Context c)throws Exception{
        return ProviderSecret.loadValue(c,ALIAS,selected(c));
    }
    static void saveSelected(Context c,String value)throws Exception{
        ProviderSecret.saveValue(c,ALIAS,selected(c),value);
    }
    static boolean saved(Context c){return list(c).contains(selected(c));}
    private LiteRouterKeys(){}
}
