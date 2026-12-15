package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public final class UpdatePresentationTest {
    @Test public void notesAreBoundToExactVersion(){
        String source="# 0.0.92\n\n- Новое\n- Ещё\n\n# 0.0.91\n- Старое";
        assertEquals("• Новое\n• Ещё",UpdatePresentation.notes(source,"0.0.92"));
        assertEquals("• Старое",UpdatePresentation.notes(source,"0.0.91"));
        assertEquals("",UpdatePresentation.notes(source,"0.0.9"));
    }
    @Test public void sizeUsesActualBytes(){assertEquals("Размер обновления: 2,0 МБ",UpdatePresentation.size(2097152));}
}
