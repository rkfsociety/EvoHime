package com.evohime.android;

import android.content.SharedPreferences;
import org.json.*;
import java.util.ArrayList;
import java.util.List;
import java.util.UUID;

/** UI labels, archive flags and selected IDs; conversation content remains in Rust storage. */
final class ChatCatalog {
    static final class Item {
        final String id,name,project;
        final boolean archived;
        Item(String id,String name,String project){this(id,name,project,false);}
        Item(String id,String name,String project,boolean archived){
            this.id=id;this.name=name;this.project=project;this.archived=archived;
        }
        Item withName(String name){return new Item(id,name,project,archived);}
        Item withArchived(boolean value){return new Item(id,name,project,value);}
    }
    private final SharedPreferences prefs;
    private final ArrayList<Item> projects=new ArrayList<>(),chats=new ArrayList<>();
    private String projectId="local",chatId="";
    ChatCatalog(SharedPreferences prefs){
        this.prefs=prefs;
        projects.add(new Item("local","Личные",""));
        try{
            JSONArray data=new JSONArray(prefs.getString("chat_projects","[]"));
            for(int i=0;i<data.length();i++){
                JSONObject item=data.getJSONObject(i);String id=item.getString("id");
                if(find(projects,id)==null)projects.add(new Item(id,item.getString("name"),""));
                else if(id.equals("local"))replaceName(projects,id,item.getString("name"));
            }
            // An explicitly empty saved catalog is intentional: never recreate deleted chats.
            if(!prefs.contains("chat_catalog"))chats.add(new Item("android-eva-chat","Основной чат","local"));
            else{
                data=new JSONArray(prefs.getString("chat_catalog","[]"));
                for(int i=0;i<data.length();i++){
                    JSONObject item=data.getJSONObject(i);String id=item.getString("id"),project=item.getString("project");
                    if(find(chats,id)==null&&find(projects,project)!=null)
                        chats.add(new Item(id,item.getString("name"),project,item.optBoolean("archived",false)));
                }
            }
        }catch(JSONException ignored){}
        String savedProject=prefs.getString("active_project","local"),savedChat=prefs.getString("active_chat","android-eva-chat");
        if(find(projects,savedProject)!=null)projectId=savedProject;
        chatId=chooseActiveId(chats,projectId,savedChat);
    }
    private static Item find(List<Item> items,String id){for(Item item:items)if(item.id.equals(id))return item;return null;}
    static ArrayList<Item> filtered(List<Item> items,String project,boolean archived){
        ArrayList<Item> result=new ArrayList<>();
        for(Item item:items)if(item.project.equals(project)&&item.archived==archived)result.add(item);
        return result;
    }
    static String chooseActiveId(List<Item> items,String project,String preferred){
        ArrayList<Item> active=filtered(items,project,false);
        if(find(active,preferred)!=null)return preferred;
        return active.isEmpty()?"":active.get(0).id;
    }
    ArrayList<Item> projects(){return new ArrayList<>(projects);}
    ArrayList<Item> chats(){return chats(projectId);}
    ArrayList<Item> chats(String project){return filtered(chats,project,false);}
    ArrayList<Item> archivedChats(String project){return filtered(chats,project,true);}
    String projectName(){return find(projects,projectId).name;}
    String chatName(){Item item=find(chats,chatId);return ChatTitle.display(item==null?"":item.name);}
    boolean needsTitle(String id){Item item=find(chats,id);return item!=null&&item.name.isEmpty();}
    boolean applyGeneratedTitle(String id,String generated){
        if(!needsTitle(id))return false;
        String title=ChatTitle.clean(generated);if(title.isEmpty())return false;
        if(!replaceName(chats,id,title))return false;persist();return true;
    }
    String chatId(){return chatId;}
    void selectProject(String id){if(find(projects,id)==null)return;projectId=id;chatId=chooseActiveId(chats,id,chatId);persist();}
    void selectChat(String id){Item item=find(chats,id);if(item!=null&&!item.archived&&item.project.equals(projectId)){chatId=id;persist();}}
    void addProject(String name){String id=UUID.randomUUID().toString();projects.add(new Item(id,name,""));projectId=id;addChat(id);}
    void addChat(String project){if(find(projects,project)==null)return;projectId=project;chatId="android-chat-"+UUID.randomUUID();chats.add(new Item(chatId,"",projectId));persist();}
    void setArchived(String id,boolean value){
        for(int i=0;i<chats.size();i++){
            Item item=chats.get(i);
            if(item.id.equals(id)){chats.set(i,item.withArchived(value));chatId=chooseActiveId(chats,projectId,chatId);persist();return;}
        }
    }
    void removeChat(String id){
        if(chats.removeIf(item->item.id.equals(id))){chatId=chooseActiveId(chats,projectId,chatId);persist();}
    }
    private boolean replaceName(ArrayList<Item> items,String id,String name){
        String trimmed=name.trim();if(trimmed.isEmpty()||trimmed.length()>80)return false;
        for(int i=0;i<items.size();i++){Item item=items.get(i);if(item.id.equals(id)){items.set(i,item.withName(trimmed));return true;}}
        return false;
    }
    void renameProject(String id,String name){if(replaceName(projects,id,name))persist();}
    void renameChat(String id,String name){if(replaceName(chats,id,name))persist();}
    private JSONArray encode(ArrayList<Item> items){
        JSONArray data=new JSONArray();
        for(Item item:items){try{data.put(new JSONObject().put("id",item.id).put("name",item.name).put("project",item.project).put("archived",item.archived));}catch(JSONException e){throw new IllegalStateException(e);}}
        return data;
    }
    private void persist(){prefs.edit().putString("chat_projects",encode(projects).toString()).putString("chat_catalog",encode(chats).toString()).putString("active_project",projectId).putString("active_chat",chatId).apply();}
}
