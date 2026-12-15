package com.evohime.android;

import java.net.HttpURLConnection;
import java.util.LinkedHashMap;
import java.util.Map;

/** Catalog requests mirror the shared Rust model gateway's client attribution. */
final class ProviderRequestIdentity {
    private static final String TITLE="EvoHime";
    private static final String REFERER="https://github.com/rkfsociety/EvoHime";
    private ProviderRequestIdentity(){}
    static Map<String,String> headers(String version){
        Map<String,String> headers=new LinkedHashMap<>();
        headers.put("User-Agent","EvoHime/"+version+" (Android)");
        headers.put("HTTP-Referer",REFERER);
        headers.put("Referer",REFERER);
        headers.put("X-Title",TITLE);
        headers.put("X-OpenRouter-Title",TITLE);
        return headers;
    }
    static void apply(HttpURLConnection connection,String version){
        for(Map.Entry<String,String> header:headers(version).entrySet())
            connection.setRequestProperty(header.getKey(),header.getValue());
    }
}
