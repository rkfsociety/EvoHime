package com.evohime.android;

import java.util.Set;

enum RouterProvider {
    LITEROUTER("literouter","LiteRouter","https://api.literouter.com/v1"),
    ROUTMY("routmy","rout.my","https://api.rout.my/v1"),
    UNOROUTER("unorouter","UnoRouter","https://api.unorouter.com/v1"),
    DEEPSEEK("deepseek","DeepSeek","https://api.deepseek.com");
    final String id,title,baseUrl;
    RouterProvider(String id,String title,String baseUrl){this.id=id;this.title=title;this.baseUrl=baseUrl;}
    static RouterProvider fromId(String id){for(RouterProvider p:values())if(p.id.equals(id))return p;return LITEROUTER;}
    String modelPref(){return this==LITEROUTER?"model":"model_"+id;}
    boolean isFree(String id,Set<String> routFree){return this==ROUTMY?routFree.contains(id):id.endsWith(":free");}
}
