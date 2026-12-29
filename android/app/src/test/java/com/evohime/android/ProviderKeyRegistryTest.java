package com.evohime.android;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.Set;
import org.junit.Test;
import static org.junit.Assert.*;

public class ProviderKeyRegistryTest {
    private static final class FakeStore implements ProviderKeyRegistry.Store{
        final Map<String,String> values=new LinkedHashMap<>(),legacy=new LinkedHashMap<>();
        boolean fail;int commits;
        public Map<String,?> values(){return new LinkedHashMap<>(values);}
        public Map<String,?> legacyLiteRouter(){return new LinkedHashMap<>(legacy);}
        public boolean commit(Map<String,String> put,Set<String> remove){
            if(fail)return false;
            commits++;for(String key:remove)values.remove(key);values.putAll(put);return true;
        }
    }
    private static ArrayList<String> ids(ProviderKeyRegistry.Snapshot s){
        ArrayList<String> result=new ArrayList<>();for(ProviderKeyRegistry.Entry e:s.entries)result.add(e.id);return result;
    }
    private static void rejected(Runnable action){
        try{action.run();fail("Expected credential operation to fail closed");}catch(IllegalStateException|IllegalArgumentException expected){}
    }

    @Test public void allLegacyFamiliesAdoptExactCiphertextWithoutCopyingOrDeleting(){
        FakeStore store=new FakeStore();
        store.values.put("key","iv0:opaque-0");store.values.put("lr_example","iv1:opaque-1");store.values.put("lr_orphan","iv2:opaque-2");
        store.values.put("key_routmy","r1:opaque-r");store.values.put("key_unorouter","u1:opaque-u");store.values.put("key_deepseek","d1:opaque-d");
        store.values.put("github_account_v1","g1:opaque-github");
        store.legacy.put("slots","lr_example");store.legacy.put("name_lr_example","Работа");store.legacy.put("name_key","Дом");store.legacy.put("selected","lr_example");
        Map<String,String> original=new LinkedHashMap<>(store.values),oldMetadata=new LinkedHashMap<>(store.legacy);
        ProviderKeyRegistry.Snapshot lr=ProviderKeyRegistry.snapshot(store,RouterProvider.LITEROUTER);
        assertEquals(java.util.List.of("key","lr_example","lr_orphan"),ids(lr));
        assertEquals("lr_example",lr.selected);assertEquals("Работа",lr.active().name);assertEquals("iv1",lr.active().revision);
        assertEquals("Дом",lr.entry("key").name);
        for(RouterProvider route:new RouterProvider[]{RouterProvider.ROUTMY,RouterProvider.UNOROUTER,RouterProvider.DEEPSEEK}){
            ProviderKeyRegistry.Snapshot state=ProviderKeyRegistry.snapshot(store,route);
            assertEquals(java.util.List.of("key_"+route.id),ids(state));
            assertEquals("key_"+route.id,state.selected);
        }
        assertEquals("rout",ProviderKeyRegistry.family(RouterProvider.ROUTMY));
        assertEquals("key_routmy",ProviderKeyRegistry.primary(RouterProvider.ROUTMY));
        for(Map.Entry<String,String> old:original.entrySet())assertEquals(old.getValue(),store.values.get(old.getKey()));
        assertEquals(oldMetadata,store.legacy);assertEquals(4,store.commits);
        ProviderKeyRegistry.snapshot(store,RouterProvider.LITEROUTER);ProviderKeyRegistry.snapshot(store,RouterProvider.ROUTMY);
        assertEquals(4,store.commits); // migration replay is read only
    }

    @Test public void namesAndActionsAreVendorScopedAndSelectionIsAlwaysExplicit(){
        FakeStore store=new FakeStore();
        String rout=ProviderKeyRegistry.add(store,RouterProvider.ROUTMY,"Работа","r1:opaque-r");
        String uno=ProviderKeyRegistry.add(store,RouterProvider.UNOROUTER,"Работа","u1:opaque-u");
        ProviderKeyRegistry.Snapshot before=ProviderKeyRegistry.snapshot(store,RouterProvider.ROUTMY);
        assertEquals("",before.selected);assertNull(before.active());
        assertTrue(rout.startsWith("pk_rout_"));assertFalse(ProviderKeyRegistry.validSlot(RouterProvider.UNOROUTER,rout));
        rejected(()->ProviderKeyRegistry.select(store,RouterProvider.UNOROUTER,rout,"","r1"));
        rejected(()->ProviderKeyRegistry.ciphertext(store,RouterProvider.ROUTMY,uno,"u1",false));
        ProviderKeyRegistry.select(store,RouterProvider.ROUTMY,rout,"","r1");
        assertEquals("r1:opaque-r",ProviderKeyRegistry.ciphertext(store,RouterProvider.ROUTMY,rout,"r1",true));
        String backup=ProviderKeyRegistry.add(store,RouterProvider.ROUTMY,"Резерв","r2:opaque-b");
        assertEquals(rout,ProviderKeyRegistry.snapshot(store,RouterProvider.ROUTMY).selected);
        ProviderKeyRegistry.remove(store,RouterProvider.ROUTMY,rout,"r1");
        assertNull(ProviderKeyRegistry.snapshot(store,RouterProvider.ROUTMY).active());
        assertEquals(java.util.List.of(backup),ids(ProviderKeyRegistry.snapshot(store,RouterProvider.ROUTMY)));
        assertFalse(store.values.containsKey(rout));assertTrue(store.values.containsKey(uno));
        rejected(()->ProviderKeyRegistry.ciphertext(store,RouterProvider.ROUTMY,backup,"r2",true));
    }

    @Test public void staleSelectedMetadataNeverFallsBackAndFailedCommitsPreserveBothValues(){
        FakeStore store=new FakeStore();
        store.values.put("key","iv0:opaque-0");store.values.put("lr_other","iv1:opaque-1");
        store.legacy.put("slots","lr_other");store.legacy.put("selected","lr_missing");
        assertNull(ProviderKeyRegistry.snapshot(store,RouterProvider.LITEROUTER).active());
        ProviderKeyRegistry.select(store,RouterProvider.LITEROUTER,"key","","iv0");
        Map<String,String> original=new LinkedHashMap<>(store.values);
        store.fail=true;
        rejected(()->ProviderKeyRegistry.update(store,RouterProvider.LITEROUTER,"key","iv0","New","iv9:replacement"));
        rejected(()->ProviderKeyRegistry.remove(store,RouterProvider.LITEROUTER,"key","iv0"));
        rejected(()->ProviderKeyRegistry.add(store,RouterProvider.LITEROUTER,"New","iv2:opaque"));
        assertEquals(original,store.values);
        store.fail=false;
        ProviderKeyRegistry.update(store,RouterProvider.LITEROUTER,"key","iv0","Changed","iv9:replacement");
        assertEquals("Changed",ProviderKeyRegistry.snapshot(store,RouterProvider.LITEROUTER).active().name);
        rejected(()->ProviderKeyRegistry.ciphertext(store,RouterProvider.LITEROUTER,"key","iv0",true));
        assertEquals("iv9:replacement",ProviderKeyRegistry.ciphertext(store,RouterProvider.LITEROUTER,"key","iv9",true));
        assertEquals("iv1:opaque-1",store.values.get("lr_other"));
    }

    @Test public void failedMigrationDoesNotTouchLegacyAndRetriesWithoutDuplicate(){
        FakeStore store=new FakeStore();
        store.values.put("key_deepseek","iv:opaque");Map<String,String> before=new LinkedHashMap<>(store.values);
        store.fail=true;rejected(()->ProviderKeyRegistry.snapshot(store,RouterProvider.DEEPSEEK));
        assertEquals(before,store.values);
        store.fail=false;assertEquals("key_deepseek",ProviderKeyRegistry.snapshot(store,RouterProvider.DEEPSEEK).selected);
        assertEquals(java.util.List.of("key_deepseek"),ids(ProviderKeyRegistry.snapshot(store,RouterProvider.DEEPSEEK)));
        assertEquals("iv:opaque",store.values.get("key_deepseek"));assertEquals(1,store.commits);
    }

    @Test public void malformedSelectedRevisionNeverActivatesAnotherKey(){
        FakeStore store=new FakeStore();
        store.values.put("key","damaged");store.values.put("lr_other","valid:opaque");
        store.legacy.put("selected","key");store.legacy.put("slots","lr_other");
        ProviderKeyRegistry.Snapshot state=ProviderKeyRegistry.snapshot(store,RouterProvider.LITEROUTER);
        assertEquals(java.util.List.of("key","lr_other"),ids(state));
        assertNull(state.active());
        rejected(()->ProviderKeyRegistry.select(store,RouterProvider.LITEROUTER,"key","",""));
        assertEquals("damaged",store.values.get("key"));
    }
    @Test public void corruptIndexNeverBecomesEmptyOrAdoptsForeignSlots(){
        FakeStore store=new FakeStore();store.values.put("key_deepseek","iv:opaque");
        ProviderKeyRegistry.snapshot(store,RouterProvider.DEEPSEEK);
        store.values.put("registry.v1.deepseek.slots","key_routmy");
        rejected(()->ProviderKeyRegistry.snapshot(store,RouterProvider.DEEPSEEK));
        assertEquals("iv:opaque",store.values.get("key_deepseek"));
    }
}
