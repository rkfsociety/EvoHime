package com.evohime.android;

import org.junit.Test;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import static org.junit.Assert.*;

public class HomeChatIndexTest {
    @Test public void searchMatchesRussianAndRepositoryWithoutCaseSensitivity(){
        assertTrue(HomeChatIndex.matches(" ева ","Ева","rkfsociety/EvoHime"));
        assertTrue(HomeChatIndex.matches("EVOHIME","Ева","rkfsociety/EvoHime"));
        assertTrue(HomeChatIndex.matches("", "Личные"));
        assertFalse(HomeChatIndex.matches("другой","Ева","main"));
    }
    @Test public void recentChatMovesToFrontAndDeduplicates(){
        assertEquals(Arrays.asList("b","a","c"),HomeChatIndex.touch(Arrays.asList("a","b","c","a"),"b"));
        assertEquals(Collections.singletonList("new"),HomeChatIndex.touch(Collections.emptyList(),"new"));
    }
    @Test public void recentsAreBounded(){
        List<String> result=HomeChatIndex.touch(Arrays.asList("1","2","3","4","5","6","7","8","9","10","11"),"new");
        assertEquals(10,result.size());assertEquals("new",result.get(0));assertEquals("9",result.get(9));
    }
    @Test public void scheduledActivityOrdersByActualTimestampInsteadOfOpeningNow(){
        java.util.Map<String,Long> times=new java.util.LinkedHashMap<>();
        times.put("opened",300L);times.put("old-scheduled",100L);times.put("new-scheduled",400L);
        assertEquals(Arrays.asList("new-scheduled","opened","old-scheduled"),
            HomeChatIndex.mergeObserved(Arrays.asList("opened"),times));
        for(int i=0;i<20;i++)times.put("other-"+i,10L+i);
        assertEquals(10,HomeChatIndex.mergeObserved(Arrays.asList("opened"),times).size());
    }
}
