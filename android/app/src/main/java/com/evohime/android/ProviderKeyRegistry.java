package com.evohime.android;

import java.util.ArrayList;
import java.util.Collections;
import java.util.LinkedHashMap;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.UUID;

/** Credential-free index logic. Ciphertexts are opaque; values are never decrypted here. */
final class ProviderKeyRegistry {
    private static final int MAX_NAME=80,MAX_NEW_KEYS=128;
    interface Store {
        Map<String,?> values();
        Map<String,?> legacyLiteRouter();
        boolean commit(Map<String,String> put,Set<String> remove);
    }
    static final class Entry {
        final String id,name,revision;
        Entry(String id,String name,String revision){this.id=id;this.name=name;this.revision=revision;}
    }
    static final class Snapshot {
        final RouterProvider provider;
        final List<Entry> entries;
        final String selected;
        Snapshot(RouterProvider provider,List<Entry> entries,String selected){
            this.provider=provider;this.entries=Collections.unmodifiableList(new ArrayList<>(entries));this.selected=selected;
        }
        Entry entry(String id){for(Entry e:entries)if(e.id.equals(id))return e;return null;}
        Entry active(){return entry(selected);}
    }
    private ProviderKeyRegistry(){}
    static String normalizeName(String value){
        if(value==null)return "";
        String name=value.trim();
        if(name.length()>MAX_NAME)return null;
        for(int i=0;i<name.length();i++)if(Character.isISOControl(name.charAt(i)))return null;
        return name;
    }
    static String primary(RouterProvider provider){return provider==RouterProvider.LITEROUTER?"key":"key_"+provider.id;}
    static String family(RouterProvider provider){return provider==RouterProvider.ROUTMY?"rout":provider.id;}
    private static String prefix(RouterProvider provider){return "registry.v1."+family(provider)+".";}
    private static String newPrefix(RouterProvider provider){return "pk_"+family(provider)+"_";}
    static boolean validSlot(RouterProvider provider,String slot){
        if(provider==null||slot==null||!slot.matches("[A-Za-z0-9_-]{1,64}"))return false;
        return primary(provider).equals(slot)
            ||(provider==RouterProvider.LITEROUTER&&slot.startsWith("lr_")&&slot.length()>3)
            ||(slot.startsWith(newPrefix(provider))&&slot.length()>newPrefix(provider).length());
    }
    private static String nameKey(RouterProvider provider,String id){return prefix(provider)+"name."+id;}
    private static String value(Map<String,?> map,String key){
        Object v=map.get(key);
        if(v==null)return "";
        if(!(v instanceof String))throw new IllegalStateException("Credential metadata unavailable");
        return (String)v;
    }
    static String revision(String encoded){
        if(encoded==null)return "";
        int colon=encoded.indexOf(':');
        return colon>0&&colon+1<encoded.length()?encoded.substring(0,colon):"";
    }
    static String displayName(Entry entry,RouterProvider provider,int index,boolean english){
        if(!entry.name.isEmpty())return entry.name;
        if(primary(provider).equals(entry.id))return english?"Primary key":"Основной ключ";
        return (english?"Key ":"Ключ ")+(index+1);
    }
    private static void write(Store store,Map<String,String> put,Set<String> remove){
        if(!store.commit(put,remove))throw new IllegalStateException("Credential registry save failed");
    }
    private static String slots(List<Entry> entries){
        ArrayList<String> ids=new ArrayList<>();
        for(Entry entry:entries)ids.add(entry.id);
        return String.join(",",ids);
    }
    /** Adopt legacy ciphertexts by reference; never decrypt, copy or delete them. */
    private static void migrate(Store store,RouterProvider provider,Map<String,?> values){
        String p=prefix(provider);
        if(values.containsKey(p+"ready")){
            if(!"1".equals(value(values,p+"ready")))throw new IllegalStateException("Credential registry version unavailable");
            return;
        }
        // Partial versioned metadata is not interpreted as an empty registry.
        for(String key:values.keySet())if(key.startsWith(p))throw new IllegalStateException("Credential registry incomplete");
        Map<String,?> legacy=provider==RouterProvider.LITEROUTER?store.legacyLiteRouter():Collections.emptyMap();
        LinkedHashSet<String> ids=new LinkedHashSet<>();
        if(!value(values,primary(provider)).isEmpty())ids.add(primary(provider));
        if(provider==RouterProvider.LITEROUTER){
            for(String slot:value(legacy,"slots").split(","))
                if(slot.startsWith("lr_")&&validSlot(provider,slot)&&!value(values,slot).isEmpty())ids.add(slot);
            // Recover encrypted orphan slots left by old two-file metadata writes.
            ArrayList<String> orphan=new ArrayList<>();
            for(String slot:values.keySet())
                if(slot.startsWith("lr_")&&validSlot(provider,slot)&&!value(values,slot).isEmpty()&&!ids.contains(slot))orphan.add(slot);
            Collections.sort(orphan);ids.addAll(orphan);
        }
        String selected=provider==RouterProvider.LITEROUTER
            ?(legacy.containsKey("selected")?value(legacy,"selected"):primary(provider)):primary(provider);
        if(!ids.contains(selected)||revision(value(values,selected)).isEmpty())selected="";
        Map<String,String> put=new LinkedHashMap<>();
        put.put(p+"ready","1");put.put(p+"slots",String.join(",",ids));put.put(p+"selected",selected);
        for(String slot:ids){
            String name=normalizeName(value(legacy,"name_"+slot));
            if(name!=null&&!name.isEmpty())put.put(nameKey(provider,slot),name);
        }
        write(store,put,Collections.emptySet());
    }
    static Snapshot snapshot(Store store,RouterProvider provider){
        if(provider==null)throw new IllegalArgumentException("Invalid provider");
        migrate(store,provider,store.values());
        Map<String,?> values=store.values();String p=prefix(provider);
        if(!"1".equals(value(values,p+"ready"))||!values.containsKey(p+"slots")||!values.containsKey(p+"selected"))
            throw new IllegalStateException("Credential registry incomplete");
        ArrayList<Entry> entries=new ArrayList<>();LinkedHashSet<String> seen=new LinkedHashSet<>();
        String stored=value(values,p+"slots");
        if(!stored.isEmpty())for(String id:stored.split(",",-1)){
            if(!validSlot(provider,id)||!seen.add(id)||value(values,id).isEmpty())
                throw new IllegalStateException("Credential registry incomplete");
            String name=normalizeName(value(values,nameKey(provider,id)));
            if(name==null)throw new IllegalStateException("Credential metadata unavailable");
            entries.add(new Entry(id,name,revision(value(values,id))));
        }
        String active=value(values,p+"selected");
        // Never choose another key on malformed/stale selection.
        if(!seen.contains(active)||revision(value(values,active)).isEmpty())active="";
        return new Snapshot(provider,entries,active);
    }
    static String ciphertext(Store store,RouterProvider provider,String id,String expectedRevision,boolean requireSelected){
        Snapshot snapshot=snapshot(store,provider);Entry entry=snapshot.entry(id);
        if(entry==null||entry.revision.isEmpty()||!entry.revision.equals(expectedRevision)
                ||(requireSelected&&!id.equals(snapshot.selected)))throw new IllegalStateException("Credential selection changed");
        String encoded=value(store.values(),id);
        if(!entry.revision.equals(revision(encoded)))throw new IllegalStateException("Credential revision changed");
        return encoded;
    }
    /** New credentials are not automatically activated, including the first key. */
    static String add(Store store,RouterProvider provider,String name,String sealed){
        Snapshot snapshot=snapshot(store,provider);String normalized=normalizeName(name);
        if(normalized==null||normalized.isEmpty()||revision(sealed).isEmpty()||snapshot.entries.size()>=MAX_NEW_KEYS)
            throw new IllegalArgumentException("Invalid new credential");
        String id=newPrefix(provider)+UUID.randomUUID();
        if(store.values().containsKey(id))throw new IllegalStateException("Credential ID conflict");
        ArrayList<Entry> entries=new ArrayList<>(snapshot.entries);entries.add(new Entry(id,normalized,revision(sealed)));
        Map<String,String> put=new LinkedHashMap<>();
        put.put(id,sealed);put.put(nameKey(provider,id),normalized);put.put(prefix(provider)+"slots",slots(entries));
        write(store,put,Collections.emptySet());return id;
    }
    static void select(Store store,RouterProvider provider,String id,String expectedSelected,String expectedRevision){
        Snapshot snapshot=snapshot(store,provider);Entry entry=snapshot.entry(id);
        if(!snapshot.selected.equals(expectedSelected)||entry==null||entry.revision.isEmpty()||!entry.revision.equals(expectedRevision))
            throw new IllegalStateException("Credential selection changed");
        write(store,Collections.singletonMap(prefix(provider)+"selected",id),Collections.emptySet());
    }
    static void update(Store store,RouterProvider provider,String id,String expectedRevision,String name,String sealed){
        Snapshot snapshot=snapshot(store,provider);Entry entry=snapshot.entry(id);String normalized=normalizeName(name);
        if(entry==null||!entry.revision.equals(expectedRevision)||normalized==null)
            throw new IllegalStateException("Credential changed");
        Map<String,String> put=new LinkedHashMap<>();Set<String> remove=new LinkedHashSet<>();
        if(normalized.isEmpty())remove.add(nameKey(provider,id));else put.put(nameKey(provider,id),normalized);
        if(sealed!=null){if(revision(sealed).isEmpty())throw new IllegalArgumentException("Invalid sealed credential");put.put(id,sealed);}
        write(store,put,remove);
    }
    static void remove(Store store,RouterProvider provider,String id,String expectedRevision){
        Snapshot snapshot=snapshot(store,provider);Entry entry=snapshot.entry(id);
        if(entry==null||!entry.revision.equals(expectedRevision))throw new IllegalStateException("Credential changed");
        ArrayList<Entry> retained=new ArrayList<>(snapshot.entries);retained.remove(entry);
        Map<String,String> put=new LinkedHashMap<>();put.put(prefix(provider)+"slots",slots(retained));
        if(id.equals(snapshot.selected))put.put(prefix(provider)+"selected","");
        Set<String> remove=new LinkedHashSet<>();remove.add(id);remove.add(nameKey(provider,id));
        write(store,put,remove);
    }
}
