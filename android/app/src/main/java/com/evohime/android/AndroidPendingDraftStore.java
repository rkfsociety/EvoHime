package com.evohime.android;

import android.content.SharedPreferences;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;

/** App-private draft storage. Never stores credentials, grants or provider configuration. */
final class AndroidPendingDraftStore implements ChatPendingDrafts.Store {
    private final SharedPreferences preferences;
    AndroidPendingDraftStore(SharedPreferences preferences){this.preferences=preferences;}
    private String key(String chat){return "pending:"+chat;}
    @Override public List<ChatPendingDrafts.Entry> read(String chat)throws JSONException{
        JSONArray data=new JSONArray(preferences.getString(key(chat),"[]"));
        if(data.length()>ChatPendingDrafts.LIMIT)throw new JSONException("Pending queue too large");
        List<ChatPendingDrafts.Entry> entries=new ArrayList<>();
        HashSet<String> ids=new HashSet<>();
        for(int i=0;i<data.length();i++){
            JSONObject row=data.getJSONObject(i);
            String turn=row.getString("turn"),prompt=row.getString("prompt");
            if(turn.isEmpty()||turn.length()>64||!ids.add(turn)||prompt.trim().isEmpty()
                    ||prompt.getBytes(java.nio.charset.StandardCharsets.UTF_8).length>16000)
                throw new JSONException("Invalid pending draft");
            entries.add(new ChatPendingDrafts.Entry(turn,prompt));
        }
        return entries;
    }
    @Override public String draft(String chat){return preferences.getString(chat,"");}
    @Override public boolean write(String chat,List<ChatPendingDrafts.Entry> entries,String draft)throws JSONException{
        JSONArray data=new JSONArray();
        for(ChatPendingDrafts.Entry entry:entries)data.put(new JSONObject().put("turn",entry.turn).put("prompt",entry.prompt));
        SharedPreferences.Editor edit=preferences.edit();
        if(entries.isEmpty())edit.remove(key(chat));else edit.putString(key(chat),data.toString());
        if(draft!=null){
            if(draft.isEmpty())edit.remove(chat);else edit.putString(chat,draft);
        }
        return edit.commit();
    }
}
