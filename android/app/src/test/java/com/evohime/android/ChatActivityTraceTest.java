package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ChatActivityTraceTest {
    @Test public void teamDelegationHasReadableActivityLabel(){
        assertEquals("Делегирование агентам Улья",ChatActivityTrace.toolLabel("hive_delegate"));
    }

    @Test public void responseAndPreparedPlanAreNotTaskCompletion(){
        ChatActivityTrace trace=new ChatActivityTrace();trace.finish(true);
        assertEquals("Ответ получен",trace.current());
        ChatActivityTrace prepared=new ChatActivityTrace();prepared.accept("prepared","");prepared.finish(true);
        assertEquals("Изменения подготовлены",prepared.current());
        ChatActivityTrace partial=new ChatActivityTrace();partial.accept("partial","");partial.finish(true);
        assertEquals("Неполный результат",partial.current());
    }
    @Test public void showsActualCallsAndReplacesRunningRow(){
        ChatActivityTrace trace=new ChatActivityTrace();
        assertEquals(0,trace.calls());
        trace.accept("model", "");
        trace.accept("tool_start", "github_read_file_range");
        assertEquals("Чтение файла GitHub",trace.current());
        assertEquals(1,trace.calls());
        trace.accept("tool_ok", "github_read_file_range");
        assertEquals(2,trace.rows().size());
        assertEquals("Готово · Чтение файла GitHub",trace.rows().get(1));
        trace.accept("model", "");
        assertEquals("Анализ результатов",trace.current());
    }
    @Test public void freeTierWaitIsNotCountedAsATool(){
        ChatActivityTrace trace=new ChatActivityTrace();
        trace.accept("model","");trace.accept("pacing","");
        assertEquals("Возможное ожидание лимита запросов",trace.current());assertEquals(0,trace.calls());
    }
    @Test public void optionalReasoningAndErrorsRemainSeparate(){
        ChatActivityTrace trace=new ChatActivityTrace();
        trace.accept("reasoning", "");assertTrue(trace.rows().isEmpty());
        trace.accept("reasoning", "actual provider text");
        trace.accept("tool_start", "web_search");
        trace.finish(false);trace.accept("model", "");
        assertTrue(trace.failed());assertTrue(trace.finished());
        assertEquals("Прервано · Поиск в интернете",trace.rows().get(1));
        assertEquals(2,trace.rows().size());
    }
    @Test public void errorsAndUnknownEventsDoNotPretendSuccess(){
        ChatActivityTrace trace=new ChatActivityTrace();
        trace.accept("tool_start", "untrusted input");trace.accept("tool_error", "untrusted input");
        trace.accept("unknown", "secret");
        assertEquals(1,trace.rows().size());
        assertEquals("Ошибка · Неизвестный инструмент",trace.rows().get(0));
    }
    @org.junit.Test public void newSearchToolsHaveReadableLabels(){
        org.junit.Assert.assertEquals("Поиск файлов GitHub",ChatActivityTrace.toolLabel("github_find_files"));
        org.junit.Assert.assertEquals("Поиск текста в файле",ChatActivityTrace.toolLabel("github_search_file"));
    }
    @Test public void reviewReconciliationHasReadableLabel(){
        assertEquals("Сопоставление замечаний ревью",ChatActivityTrace.toolLabel("review_reconcile"));
    }
    @Test public void automaticExpansionIsNotALimitOrAToolCall(){
        ChatActivityTrace trace=new ChatActivityTrace();
        trace.accept("budget_expanded","");
        assertEquals("Продолжаю сложную задачу",trace.current());assertFalse(trace.limited());assertEquals(0,trace.calls());
        trace.accept("budget","stalled");trace.finish(true);
        assertTrue(trace.limited());assertTrue(trace.rows().get(1).contains("нет новых результатов"));
        assertEquals("Проверка GitHub Actions",ChatActivityTrace.toolLabel("github_actions"));
    }
    @Test public void concreteActivityAndRecentHistoryRemainVisible(){
        ChatActivityTrace trace=new ChatActivityTrace();
        trace.accept("tool_start","github_read_file_range||js/data/model.js");
        assertEquals("Чтение файла GitHub · js/data/model.js",trace.current());
        trace.accept("tool_ok","github_read_file_range||js/data/model.js");
        assertEquals("Готово · Чтение файла GitHub · js/data/model.js",trace.recentRows(1).get(0));
        trace.accept("tool_start","github_actions|logs|#42");
        assertEquals("Чтение журнала CI · #42",trace.current());
        trace.accept("tool_error","github_actions|logs|#42");
        for(int i=0;i<200;i++)trace.accept("model","");
        trace.accept("tool_start","github_propose_patch||index.html");
        assertTrue(trace.omittedRows()>0);assertEquals(160,trace.rows().size());
        assertTrue(trace.recentRows(1).get(0).contains("index.html"));
        trace.accept("tool_ok","github_propose_patch||index.html");
        assertEquals("Готово · Редактирование файлов (без push) · index.html",trace.recentRows(1).get(0));
        assertEquals("Неизвестный инструмент",ChatActivityTrace.toolLabel("unknown||secret"));
    }
    @Test public void restoredContextIsNotCountedAsAnExecutedTool(){
        ChatActivityTrace trace=new ChatActivityTrace();
        trace.accept("reads_restored","7");
        assertEquals("Восстановлен контекст GitHub",trace.current());assertEquals(0,trace.calls());
        trace.accept("reads_restored","untrusted");assertEquals(1,trace.rows().size());
    }
    @Test public void newAttemptMarksOldRunningActionInterrupted(){
        ChatActivityTrace trace=new ChatActivityTrace();
        trace.accept("tool_start","github_find_files");
        trace.accept("attempt_resumed","");
        assertEquals("Прервано · Поиск файлов GitHub",trace.rows().get(0));
        assertEquals("Возобновление задачи",trace.current());assertFalse(trace.finished());
        trace.accept("tool_start","github_read_file_range");trace.accept("tool_ok","github_read_file_range");
        assertEquals(2,trace.calls());
    }
    @Test public void skippedReadsAndBudgetDoNotPretendCompletion(){
        ChatActivityTrace trace=new ChatActivityTrace();
        trace.accept("tool_start","github_find_files");trace.accept("tool_ok","github_find_files");
        trace.accept("tool_skipped","github_find_files");
        trace.accept("tool_limited","github_search_file");
        assertEquals(1,trace.calls());
        trace.accept("budget","calls");trace.accept("saving","");
        trace.finish(true);
        assertTrue(trace.limited());assertFalse(trace.failed());
        assertEquals("Результат ограничен лимитом",trace.current());
        assertTrue(trace.rows().get(1).contains("пропущен"));
        assertTrue(trace.rows().get(2).contains("лимита"));
    }
    @Test public void restoredReadIsShownSeparatelyFromSkippedRepeat(){
        ChatActivityTrace trace=new ChatActivityTrace();
        trace.accept("tool_start","github_read_file_range");trace.accept("tool_ok","github_read_file_range");
        trace.accept("tool_restored","github_read_file_range");
        trace.accept("tool_skipped","github_read_file_range");
        assertEquals(1,trace.calls());
        assertFalse(trace.limited());assertFalse(trace.failed());
        assertTrue(trace.rows().get(1).contains("восстановлен из кеша"));
        assertTrue(trace.rows().get(2).contains("пропущен"));
        assertFalse(trace.rows().get(1).contains("пропущен"));
    }

    @Test public void activeHeaderRowIsNotRepeatedInVisibleHistory(){
        ChatActivityTrace trace=new ChatActivityTrace();
        trace.accept("model","");
        assertEquals(1,trace.rows().size());
        assertTrue(trace.historyRows().isEmpty());
        trace.accept("tool_start","github_read|file|README.md");
        assertEquals(2,trace.rows().size());
        assertEquals(1,trace.historyRows().size());
        trace.accept("tool_ok","github_read|file|README.md");
        assertEquals(2,trace.historyRows().size());
        trace.finish(true);
        assertEquals(trace.rows(),trace.historyRows());
    }
}
