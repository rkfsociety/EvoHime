package com.evohime.android;

import java.util.HashMap;

/** In-memory drafts isolated by immutable conversation ID. */
final class ChatDrafts {
    private final HashMap<String,String> drafts=new HashMap<>();
    String get(String id){return drafts.getOrDefault(id,"");}
    void put(String id,String value){if(value.isEmpty())drafts.remove(id);else drafts.put(id,value);}
}
