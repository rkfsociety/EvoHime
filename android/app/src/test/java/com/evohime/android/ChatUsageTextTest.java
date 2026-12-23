package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatUsageTextTest {
    @Test public void compactShowsTokensAndCacheWithoutExpanding(){
        String s=ChatUsageText.format(9,0,132591,2000,107532,0,0,9,0,0,false);
        assertTrue(s.contains("Запросов модели: 9"));
        assertTrue(s.contains("Токены: 134 591"));
        assertTrue(s.contains("Вход: 132 591 · выход: 2 000"));
        assertTrue(s.contains("Из кеша: 107 532 (81.1%)"));
        assertFalse(s.contains("Стоимость неизвестна"));
        assertFalse(s.contains("Вход без кеша:"));
    }
    @Test public void expandedShowsUncachedAndCoverage(){
        String s=ChatUsageText.format(2,0,100,20,80,0,2,0,1000,1000,true);
        assertTrue(s.contains("≈ $0.000001"));
        assertTrue(s.contains("Вход без кеша: 20"));
        assertTrue(s.contains("Ответы со статистикой: 2 / 2"));
        assertTrue(s.contains("Ответы с данными кеша: 2 / 2"));
    }
    @Test public void partialCacheIsNotReportedAsMiss(){
        String s=ChatUsageText.format(3,1,100,20,80,1,0,2,0,0,true);
        assertTrue(s.contains("Токены: 120 (неполные данные)"));
        assertTrue(s.contains("Из кеша: 80 (неполные данные)"));
        assertTrue(s.contains("Вход без кеша: нет полных данных"));
        assertTrue(s.contains("Ответы с данными кеша: 1 / 3"));
        assertFalse(s.contains("80.0%"));
    }
    @Test public void unknownAndRealZeroAreDifferent(){
        assertEquals("",ChatUsageText.format(0,0,0,0,0,0,0,0,0,0,false));
        String missing=ChatUsageText.format(1,1,0,0,0,0,0,0,0,0,false);
        assertTrue(missing.contains("Токены: нет данных"));
        assertTrue(missing.contains("Кеш: нет данных"));
        String zero=ChatUsageText.format(1,0,100,0,0,0,0,1,0,0,false);
        assertTrue(zero.contains("Из кеша: 0 (0.0%)"));
        String unknownCache=ChatUsageText.format(1,0,100,0,0,1,0,1,0,0,false);
        assertTrue(unknownCache.contains("Кеш: нет данных"));
    }
}
