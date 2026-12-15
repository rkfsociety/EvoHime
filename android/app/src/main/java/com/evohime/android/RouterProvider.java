package com.evohime.android;

import java.util.Set;

enum RouterProvider {
    LITEROUTER("literouter","LiteRouter"),
    ROUTMY("routmy","rout.my"),
    UNOROUTER("unorouter","UnoRouter"),
    DEEPSEEK("deepseek","DeepSeek");
    final String id,title;
    RouterProvider(String id,String title){this.id=id;this.title=title;}
    static RouterProvider fromId(String id){for(RouterProvider p:values())if(p.id.equals(id))return p;return LITEROUTER;}
    String modelPref(){return this==LITEROUTER?"model":"model_"+id;}
    boolean isFree(String id,Set<String> catalogFree){
        if(catalogFree.contains(id))return true;
        // A saved model may be displayed before catalog refresh. Only known suffix
        // providers have a local presentation fallback, not a billing guarantee.
        return (this==LITEROUTER||this==UNOROUTER)&&(id.endsWith(":free")||id.endsWith("@free"));
    }
}
