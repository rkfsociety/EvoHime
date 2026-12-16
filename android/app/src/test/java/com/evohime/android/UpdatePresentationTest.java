package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public final class UpdatePresentationTest {
    @Test public void historyKeepsOnlyObservedVersionsAndCurrentFirst(){
        assertEquals(java.util.Arrays.asList("0.0.103","0.0.102","0.0.99"),
            UpdatePresentation.historyVersions("0.0.102\n0.0.99\n0.0.102\ninvalid\n0.0.10x","0.0.103"));
        assertEquals(java.util.Collections.singletonList("0.0.103"),UpdatePresentation.historyVersions("","0.0.103"));
    }
    @Test public void historyIsBoundedWithoutPartialVersion(){
        StringBuilder history=new StringBuilder();
        for(int i=1;i<=200;i++)history.append("0.0.").append(i).append('\n');
        assertEquals(100,UpdatePresentation.historyVersions(history.toString(),"0.0.201").size());
    }
    @Test public void notesAreBoundToExactVersion(){
        String source="# 0.0.92\n\n- Новое\n- Ещё\n\n# 0.0.91\n- Старое";
        assertEquals("• Новое\n• Ещё",UpdatePresentation.notes(source,"0.0.92"));
        assertEquals("• Старое",UpdatePresentation.notes(source,"0.0.91"));
        assertEquals("",UpdatePresentation.notes(source,"0.0.9"));
    }
    @Test public void statusDoesNotClaimCurrentOnErrorOrDuringCheck(){
        assertTrue(UpdatePresentation.isCurrent(false,"Установлена последняя версия"));
        assertFalse(UpdatePresentation.isCurrent(true,"Установлена последняя версия"));
        assertEquals(" · 0.0.94 ✓",UpdatePresentation.summary("0.0.94",null,"Установлена последняя версия"));
        assertEquals(" · не проверено",UpdatePresentation.summary("0.0.94",null,"Не удалось проверить обновления"));
        assertEquals(" · 0.0.95 доступна",UpdatePresentation.summary("0.0.94","0.0.95","Скачивание · 68%"));
        assertEquals(" · 0.0.94",UpdatePresentation.summary("0.0.94",null,"Проверка обновлений…"));
    }
    @Test public void bannerShowsActualOperationInsteadOfStaleReadyState(){
        assertEquals("Скачивание · 68%",UpdatePresentation.banner("Скачивание · 68%",false,true,false));
        assertEquals("Проверка обновлений…",UpdatePresentation.banner("Проверка обновлений…",true,true,false));
        assertEquals("Не удалось скачать обновление",UpdatePresentation.banner("Не удалось скачать обновление",false,false,false));
        assertEquals("Обновление готово",UpdatePresentation.banner("Обновление готово к установке",true,false,false));
    }
    @Test public void sizeUsesActualBytes(){assertEquals("Размер обновления: 2,0 МБ",UpdatePresentation.size(2097152));}
}
