package com.evohime.android;

import android.content.SharedPreferences;
import org.json.*;
import java.util.ArrayList;
import java.util.UUID;

/** UI labels and selected IDs only; conversation content remains in Rust storage. */
final class ChatCatalog {
    static final class Item { final String id,name,project; Item(String id,String name,String project){this.id=id;this.name=name;this.project=project;} }
    private final SharedPreferences prefs;
    private final ArrayList<Item> projects=new ArrayList<>(),chats=new ArrayList<>();
    private String projectId="local",chatId="android-eva-chat";
    ChatCatalog(SharedPreferences prefs){
        this.prefs=prefs;
        projects.add(new Item("local","Личные",""));chats.add(new Item("android-eva-chat","Основной чат","local"));
        try{
            JSONArray data=new JSONArray(prefs.getString("chat_projects","[]"));
            for(int i=0;i<data.length();i++){JSONObject item=data.getJSONObject(i);String id=item.getString("id");if(find(projects,id)==null)projects.add(new Item(id,item.getString("name"),""));else if(id.equals("local"))replaceName(projects,id,item.getString("name"));}
            data=new JSONArray(prefs.getString("chat_catalog","[]"));
            for(int i=0;i<data.length();i++){JSONObject item=data.getJSONObject(i);String id=item.getString("id"),project=item.getString("project");if(find(chats,id)==null&&find(projects,project)!=null)chats.add(new Item(id,item.getString("name"),project));else if(id.equals("android-eva-chat")&&project.equals("local"))replaceName(chats,id,item.getString("name"));}
        }catch(JSONException ignored){}
        String savedProject=prefs.getString("active_project","local"),savedChat=prefs.getString("active_chat","android-eva-chat");
        if(find(projects,savedProject)!=null)projectId=savedProject;
        Item selected=find(chats,savedChat);if(selected!=null&&selected.project.equals(projectId))chatId=savedChat;else selectProject(projectId);
    }
    private Item find(ArrayList<Item> items,String id){for(Item item:items)if(item.id.equals(id))return item;return null;}
    ArrayList<Item> projects(){return new ArrayList<>(projects);}
    ArrayList<Item> chats(){return chats(projectId);}
    ArrayList<Item> chats(String project){ArrayList<Item> items=new ArrayList<>();for(Item item:chats)if(item.project.equals(project))items.add(item);return items;}
    String projectName(){return find(projects,projectId).name;}
    String chatName(){return ChatTitle.display(find(chats,chatId).name);}
    boolean needsTitle(String id){Item item=find(chats,id);return item!=null&&item.name.isEmpty();}
    boolean applyGeneratedTitle(String id,String generated){
        if(!needsTitle(id))return false;
        String title=ChatTitle.clean(generated);if(title.isEmpty())return false;
        if(!replaceName(chats,id,title))return false;persist();return true;
    }
    String chatId(){return chatId;}
    void selectProject(String id){if(find(projects,id)==null)return;projectId=id;ArrayList<Item> items=chats();if(items.isEmpty())addChat(projectId);else{chatId=items.get(0).id;persist();}}
    void selectChat(String id){Item item=find(chats,id);if(item!=null&&item.project.equals(projectId)){chatId=id;persist();}}
    void addProject(String name){String id=UUID.randomUUID().toString();projects.add(new Item(id,name,""));projectId=id;addChat(id);}
    void addChat(String project){if(find(projects,project)==null)return;projectId=project;chatId="android-chat-"+UUID.randomUUID();chats.add(new Item(chatId,"",projectId));persist();}
    private boolean replaceName(ArrayList<Item> items,String id,String name){
        String trimmed=name.trim();if(trimmed.isEmpty()||trimmed.length()>80)return false;
        for(int i=0;i<items.size();i++){Item item=items.get(i);if(item.id.equals(id)){items.set(i,new Item(item.id,trimmed,item.project));return true;}}
        return false;
    }
    void renameProject(String id,String name){if(replaceName(projects,id,name))persist();}
    void renameChat(String id,String name){if(replaceName(chats,id,name))persist();}
    private JSONArray encode(ArrayList<Item> items){JSONArray data=new JSONArray();for(Item item:items){try{data.put(new JSONObject().put("id",item.id).put("name",item.name).put("project",item.project));}catch(JSONException e){throw new IllegalStateException(e);}}return data;}
    private void persist(){prefs.edit().putString("chat_projects",encode(projects).toString()).putString("chat_catalog",encode(chats).toString()).putString("active_project",projectId).putString("active_chat",chatId).apply();}
}
