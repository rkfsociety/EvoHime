package com.evohime.android;

import org.json.JSONObject;
import org.junit.Test;
import static org.junit.Assert.*;

public class LiteRouterAccountPresentationTest {
    private static JSONObject snapshot() throws Exception{
        return new JSONObject("{"+
            "\"fetched_at_ms\":1766400000000,"+
            "\"stale\":true,"+
            "\"balance_error\":\"http_503\","+
            "\"balance\":{"+
              "\"plan\":\"pro\",\"plan_billing\":\"recurring\",\"plan_ends_at\":\"2027-01-05T14:20:00+07:00\","+
              "\"daily\":{\"limit\":1000,\"used\":312.5,\"remaining\":687.5,\"resets_at\":\"2026-12-13T00:00:00+07:00\"},"+
              "\"permanent_credit\":24890.41,\"spendable\":25577.91,"+
              "\"key\":{\"daily_limit\":null,\"daily_used\":null,\"per_request_limit\":2.5,\"use_permanent_credit\":true},"+
              "\"free\":{\"hourly\":{\"limit\":200,\"used\":12,\"remaining\":188,\"frees_at\":null},"+
                "\"four_hour\":{\"limit\":600,\"used\":40,\"remaining\":560,\"frees_at\":null},"+
                "\"per_model\":[{\"model\":\"deepseek:free\",\"hourly\":{\"remaining\":0,\"limit\":50,\"frees_at\":\"2026-12-23T01:00:00Z\"}}]}},"+
            "\"usage\":{\"start\":\"2026-12-01\",\"end\":\"2026-12-22\",\"total\":{\"requests\":99},"+
              "\"daily\":["+
                "{\"date\":\"2026-12-20\",\"requests\":3,\"successful\":2,\"input_tokens\":120,\"output_tokens\":30,\"credits\":1.5,\"total\":0.25},"+
                "{\"date\":\"2026-12-22\",\"requests\":4,\"successful\":4,\"input_tokens\":80,\"output_tokens\":20,\"cached_tokens\":10,\"reasoning_tokens\":5,\"credits\":2,\"total\":0.5,"+
                  "\"models\":[{\"model\":\"deepseek:free\",\"requests\":4,\"input_tokens\":80,\"output_tokens\":20,\"credits\":2,\"total\":0.5}]}"+
              "]}"+
            "}");
    }

    @Test public void formatsPlanWindowsAndStaleMarker() throws Exception{
        String text=LiteRouterAccountPresentation.format(snapshot(),30);
        assertTrue(text.contains("Данные устарели"));
        assertTrue(text.contains("Тариф · pro · recurring"));
        assertTrue(text.contains("Доступные кредиты · 25577.91"));
        assertTrue(text.contains("Дневные кредиты · 687.5 / 1000"));
        assertTrue(text.contains("за запрос 2.5"));
        assertTrue(text.contains("Бесплатные · час · 188 / 200"));
        assertTrue(text.contains("deepseek:free"));
        assertTrue(text.contains("Ошибка обновления баланса · http_503"));
    }

    @Test public void usageWindowFiltersDaysAndModels() throws Exception{
        String week=LiteRouterAccountPresentation.format(snapshot(),7);
        assertTrue(week.contains("Статистика за 7 дн."));
        assertTrue(week.contains("Итого · запросов 7 · успешных 6"));
        assertTrue(week.contains("токены 200 / 50"));
        assertTrue(week.contains("кэш 10"));
        assertTrue(week.contains("кредиты 3.5 · всего 0.75"));
        assertTrue(week.contains("2026-12-22"));
        assertTrue(week.contains("deepseek:free · запросов 4"));
        String month=LiteRouterAccountPresentation.format(snapshot(),30);
        assertTrue(month.contains("Статистика за 30 дн."));
    }

    @Test public void missingValuesStayUnknown(){
        assertEquals("—",LiteRouterAccountPresentation.number(null));
        assertEquals("—",LiteRouterAccountPresentation.date(JSONObject.NULL));
        assertEquals("42",LiteRouterAccountPresentation.number(42.0));
        assertEquals("1.5",LiteRouterAccountPresentation.number(1.5));
        assertEquals("Не удалось получить данные аккаунта.",LiteRouterAccountPresentation.format(new JSONObject(),30));
    }

    @Test public void compactRowsKeepOnlySelectedModelAndRealCounters() throws Exception{
        java.util.List<LiteRouterAccountPresentation.Quota> rows=LiteRouterAccountPresentation.compactQuotas(snapshot(),"deepseek:free",false);
        assertEquals(4,rows.size());
        assertEquals("312.5",rows.get(0).used);
        assertTrue(rows.get(0).hasReset());
        assertEquals("687.5",rows.get(0).remaining);
        assertEquals(31,rows.get(0).percent);
        assertEquals("12",rows.get(1).used);
        assertEquals(100,rows.get(3).percent);
        assertEquals("0",rows.get(3).remaining);
        assertEquals(3,LiteRouterAccountPresentation.compactQuotas(snapshot(),"other",true).size());
        assertTrue(LiteRouterAccountPresentation.compactSummary(snapshot(),true).contains("Available credits"));
        assertFalse(LiteRouterAccountPresentation.compactSummary(snapshot(),false).contains("http_503"));
    }

    @Test public void compactUnknownQuotaDoesNotInventProgress() throws Exception{
        LiteRouterAccountPresentation.Quota row=LiteRouterAccountPresentation.quota("test",new JSONObject("{\"limit\":200,\"remaining\":null}"));
        assertEquals(-1,row.percent);
        assertEquals("—",row.used);
        assertEquals("—",row.remaining);
        assertEquals("—",row.reset);
        assertFalse(row.hasReset());
        row=LiteRouterAccountPresentation.quota("test",new JSONObject("{\"limit\":200,\"used\":12}"));
        assertEquals("188",row.remaining);
        assertEquals(6,row.percent);
    }
    @Test public void chatPreviewUsesConfirmedAccountWindowsAndKeepsMissingUnknown() throws Exception{
        JSONObject data=snapshot();
        java.util.List<LiteRouterAccountPresentation.Quota> rows=LiteRouterAccountPresentation.chatPreviewQuotas(data,true,false);
        assertEquals(2,rows.size());
        assertEquals("12",rows.get(0).used);
        assertEquals("188",rows.get(0).remaining);
        assertEquals("—",rows.get(0).reset);
        assertEquals("Free 1ч · 12 исп. / 188 ост.",LiteRouterAccountPresentation.chatQuotaLine(rows.get(0),false));
        assertFalse(LiteRouterAccountPresentation.chatQuotaLine(rows.get(0),true).contains("reset"));
        assertEquals("560",rows.get(1).remaining);
        assertEquals(1,LiteRouterAccountPresentation.chatPreviewQuotas(data,false,true).size());
        assertEquals("687.5",LiteRouterAccountPresentation.chatPreviewQuotas(data,false,true).get(0).remaining);
        assertTrue(LiteRouterAccountPresentation.chatPreviewQuotas(new JSONObject(),true,true).isEmpty());
        JSONObject partial=new JSONObject("{\"balance\":{\"free\":{\"hourly\":{\"limit\":200,\"used\":null,\"remaining\":null}}}}");
        assertEquals("—",LiteRouterAccountPresentation.chatPreviewQuotas(partial,true,true).get(0).remaining);
        assertFalse(LiteRouterAccountPresentation.chatQuotaLine(rows.get(0),false).contains("deepseek"));
        JSONObject paidOnly=new JSONObject("{\"balance\":{\"daily\":{\"limit\":1000,\"remaining\":900}}}");
        assertTrue(LiteRouterAccountPresentation.chatPreviewQuotas(paidOnly,true,true).isEmpty());
        LiteRouterAccountPresentation.Quota inconsistent=LiteRouterAccountPresentation.quota("test",new JSONObject("{\"limit\":10,\"used\":8,\"remaining\":9}"));
        assertEquals("—",inconsistent.used);assertEquals("—",inconsistent.remaining);assertEquals(-1,inconsistent.percent);
    }

    @Test public void chatSnapshotDistinguishesRealFreshStaleAndNullError() throws Exception{
        long now=1766400000000L;
        JSONObject data=snapshot();
        assertTrue(LiteRouterAccountPresentation.chatSnapshotStale(data,false,now));
        data.put("stale",false).put("balance_error",JSONObject.NULL);
        assertFalse(LiteRouterAccountPresentation.hasBalanceError(data));
        assertFalse(LiteRouterAccountPresentation.chatSnapshotStale(data,false,now));
        assertTrue(LiteRouterAccountPresentation.chatSnapshotStale(data,true,now));
        assertTrue(LiteRouterAccountPresentation.chatSnapshotStale(data,false,now+120_001L));
        assertTrue(LiteRouterAccountPresentation.chatSnapshotStale(data,false,now-1));
        assertTrue(LiteRouterAccountPresentation.chatSnapshotStale(new JSONObject(),false,now));
        assertFalse(LiteRouterAccountPresentation.chatSnapshotStale(null,false,now));
        data.put("balance_error","http_503");
        assertTrue(LiteRouterAccountPresentation.chatSnapshotStale(data,false,now));
    }

}
