package com.evohime.android;

import java.time.LocalDate;
import java.time.OffsetDateTime;
import java.time.format.DateTimeFormatter;
import java.util.Locale;
import org.json.JSONArray;
import org.json.JSONObject;

/** Formats the read-only LiteRouter account snapshot for the Android settings UI. */
final class LiteRouterAccountPresentation {
    private LiteRouterAccountPresentation(){}

    static String number(Object value){
        if(value instanceof Number){
            double number=((Number)value).doubleValue();
            if(!Double.isFinite(number))return "—";
            if(number==Math.rint(number)&&Math.abs(number)<1e15)return String.valueOf((long)number);
            String text=String.format(Locale.ROOT,"%.2f",number);
            while(text.endsWith("0"))text=text.substring(0,text.length()-1);
            if(text.endsWith("."))text=text.substring(0,text.length()-1);
            return text;
        }
        if(value instanceof String&&!((String)value).trim().isEmpty())return ((String)value).trim();
        return "—";
    }

    static String date(Object value){
        if(!(value instanceof String)||((String)value).trim().isEmpty())return "—";
        String raw=((String)value).trim();
        try{
            return OffsetDateTime.parse(raw).format(DateTimeFormatter.ofPattern("dd.MM.yyyy HH:mm",Locale.ROOT));
        }catch(RuntimeException ignored){
            return raw;
        }
    }

    private static String tokenText(JSONObject value){
        if(value==null)return "—";
        return number(value.opt("input_tokens"))+" / "+number(value.opt("output_tokens"));
    }

    private static String usageLine(String prefix,JSONObject counters,boolean successful){
        StringBuilder line=new StringBuilder(prefix);
        line.append(" · запросов ").append(number(counters.opt("requests")));
        if(successful&&counters.has("successful"))line.append(" · успешных ").append(number(counters.opt("successful")));
        line.append("\n  токены ").append(tokenText(counters));
        if(counters.has("cached_tokens"))line.append(" · кэш ").append(number(counters.opt("cached_tokens")));
        if(counters.has("reasoning_tokens"))line.append(" · рассуждения ").append(number(counters.opt("reasoning_tokens")));
        if(counters.has("credits")||counters.has("total")){
            line.append("\n  кредиты ").append(number(counters.opt("credits")));
            if(counters.has("total"))line.append(" · всего ").append(number(counters.opt("total")));
        }
        return line.toString();
    }

    private static LocalDate lastUsageDate(JSONObject usage,JSONArray days){
        String end=usage.optString("end","");
        LocalDate parsed=parseDate(end);
        if(parsed!=null)return parsed;
        LocalDate latest=null;
        for(int i=0;i<days.length();i++){
            JSONObject day=days.optJSONObject(i);
            if(day==null)continue;
            LocalDate date=parseDate(day.optString("date",""));
            if(date!=null&&(latest==null||date.isAfter(latest)))latest=date;
        }
        return latest;
    }

    private static LocalDate parseDate(String value){
        try{
            return LocalDate.parse(value);
        }catch(RuntimeException ignored){
            return null;
        }
    }

    private static void addCounters(JSONObject source,double[] values,boolean[] seen){
        String[] keys={"requests","successful","input_tokens","output_tokens","cached_tokens","reasoning_tokens","credits","total"};
        for(int i=0;i<keys.length;i++){
            Object raw=source.opt(keys[i]);
            if(raw instanceof Number){
                double value=((Number)raw).doubleValue();
                if(Double.isFinite(value)){values[i]+=value;seen[i]=true;}
            }
        }
    }

    private static JSONObject rangeTotal(JSONObject usage,int days){
        JSONArray daily=usage.optJSONArray("daily");
        JSONObject result=new JSONObject();
        if(daily==null||daily.length()==0){
            JSONObject total=usage.optJSONObject("total");
            return total==null?result:total;
        }
        LocalDate reference=lastUsageDate(usage,daily);
        LocalDate cutoff=reference==null?null:reference.minusDays(Math.max(1,days)-1L);
        double[] values=new double[8];
        boolean[] seen=new boolean[8];
        for(int i=0;i<daily.length();i++){
            JSONObject day=daily.optJSONObject(i);
            if(day==null)continue;
            LocalDate date=parseDate(day.optString("date",""));
            if(cutoff!=null&&date!=null&&date.isBefore(cutoff))continue;
            addCounters(day,values,seen);
        }
        String[] keys={"requests","successful","input_tokens","output_tokens","cached_tokens","reasoning_tokens","credits","total"};
        try{
            for(int i=0;i<keys.length;i++){
                if(!seen[i])continue;
                if(keys[i].equals("requests")||keys[i].equals("successful")||keys[i].endsWith("_tokens")){
                    result.put(keys[i],Math.round(values[i]));
                }else{
                    result.put(keys[i],values[i]);
                }
            }
        }catch(Exception ignored){}
        return result;
    }

    static final class Quota {
        final String label,used,remaining,limit,reset;
        final int percent;
        Quota(String label,String used,String remaining,String limit,String reset,int percent){
            this.label=label;this.used=used;this.remaining=remaining;this.limit=limit;
            this.reset=reset;this.percent=percent;
        }
        boolean hasReset(){return !reset.isEmpty()&&!"—".equals(reset);}
    }

    private static Double nonnegative(Object value){
        if(!(value instanceof Number))return null;
        double n=((Number)value).doubleValue();
        return Double.isFinite(n)&&n>=0?n:null;
    }

    static Quota quota(String label,JSONObject value){
        if(value==null||value.length()==0)return null;
        Double limit=nonnegative(value.opt("limit")),used=nonnegative(value.opt("used")),remaining=nonnegative(value.opt("remaining"));
        if(limit!=null){
            if(used==null&&remaining!=null&&remaining<=limit)used=limit-remaining;
            if(remaining==null&&used!=null&&used<=limit)remaining=limit-used;
        }
        boolean consistent=limit==null||((used==null||used<=limit)&&(remaining==null||remaining<=limit)&&
            (used==null||remaining==null||Math.abs(used+remaining-limit)<0.000001*Math.max(1,limit)));
        if(!consistent){used=null;remaining=null;}
        int percent=consistent&&limit!=null&&limit>0&&used!=null?(int)Math.round(100*used/limit):-1;
        Object reset=value.opt("frees_at");
        if(!(reset instanceof String))reset=value.opt("resets_at");
        return new Quota(label,number(used),number(remaining),number(limit),compactReset(reset),percent);
    }

    private static String compactReset(Object value){
        if(!(value instanceof String))return "—";
        try{return OffsetDateTime.parse((String)value).atZoneSameInstant(java.time.ZoneId.systemDefault())
            .format(DateTimeFormatter.ofPattern("dd.MM.yyyy HH:mm",Locale.ROOT));}
        catch(RuntimeException ignored){return "—";}
    }

    static String compactLabel(boolean english,String ru,String en){return english?en:ru;}

    static String compactSummary(JSONObject snapshot,boolean english){
        JSONObject balance=snapshot.optJSONObject("balance");
        if(balance==null)return compactLabel(english,"Нет данных","No data");
        return compactLabel(english,"Тариф","Plan")+" · "+number(balance.opt("plan"))+"\n"+
            compactLabel(english,"Доступные кредиты","Available credits")+" · "+number(balance.opt("spendable"));
    }

    private static void addQuota(java.util.List<Quota> rows,String label,JSONObject value){
        Quota row=quota(label,value);
        if(row!=null)rows.add(row);
    }

    static java.util.List<Quota> compactQuotas(JSONObject snapshot,String selectedModel,boolean english){
        java.util.List<Quota> rows=new java.util.ArrayList<>();
        JSONObject balance=snapshot.optJSONObject("balance");
        if(balance==null)return rows;
        addQuota(rows,compactLabel(english,"Дневные кредиты","Daily credits"),balance.optJSONObject("daily"));
        JSONObject key=balance.optJSONObject("key");
        if(key!=null&&nonnegative(key.opt("daily_limit"))!=null&&key.optDouble("daily_limit")>0){
            JSONObject window=new JSONObject();
            try{
                window.put("limit",key.opt("daily_limit"));
                window.put("used",key.opt("daily_used"));
                window.put("resets_at",key.opt("resets_at"));
            }catch(org.json.JSONException ignored){}
            addQuota(rows,compactLabel(english,"Дневной лимит ключа","Key daily limit"),window);
        }
        JSONObject free=balance.optJSONObject("free");
        if(free==null)return rows;
        addQuota(rows,compactLabel(english,"Бесплатные · час","Free · hourly"),free.optJSONObject("hourly"));
        addQuota(rows,compactLabel(english,"Бесплатные · 4 часа","Free · 4 hours"),free.optJSONObject("four_hour"));
        JSONArray models=free.optJSONArray("per_model");
        if(models!=null&&selectedModel!=null&&!selectedModel.isEmpty())for(int i=0;i<models.length();i++){
            JSONObject row=models.optJSONObject(i);
            if(row==null||!selectedModel.equals(row.optString("model",row.optString("id",""))))continue;
            addQuota(rows,selectedModel+" · "+compactLabel(english,"час","hour"),row.optJSONObject("hourly"));
            addQuota(rows,selectedModel+" · "+compactLabel(english,"4 часа","4 hours"),row.optJSONObject("four_hour"));
            break;
        }
        return rows;
    }

    /** A chat preview uses account request windows for free models, never other models' caps. */
    static java.util.List<Quota> chatPreviewQuotas(JSONObject snapshot,boolean freeModel,boolean english){
        java.util.List<Quota> rows=new java.util.ArrayList<>();
        if(snapshot==null)return rows;
        JSONObject balance=snapshot.optJSONObject("balance");
        if(balance==null)return rows;
        JSONObject free=balance.optJSONObject("free");
        if(freeModel&&free!=null){
            addQuota(rows,compactLabel(english,"Free 1ч","Free 1h"),free.optJSONObject("hourly"));
            addQuota(rows,compactLabel(english,"Free 4ч","Free 4h"),free.optJSONObject("four_hour"));
        }
        if(!freeModel){
            addQuota(rows,compactLabel(english,"Кредиты/день","Credits/day"),balance.optJSONObject("daily"));
        }
        return rows;
    }

    static boolean hasBalanceError(JSONObject snapshot){
        Object error=snapshot.opt("balance_error");
        return error instanceof String&&!((String)error).isEmpty();
    }

    /** Old responses remain visible in details only, explicitly identified as stale. */
    static boolean chatSnapshotStale(JSONObject snapshot,boolean refreshFailed,long nowMs){
        if(snapshot==null)return false;
        long fetched=snapshot.optLong("fetched_at_ms",0);
        return refreshFailed||snapshot.optBoolean("stale",false)||hasBalanceError(snapshot)
            ||fetched<=0||fetched>nowMs||nowMs-fetched>120_000L;
    }

    static String chatQuotaLine(Quota row,boolean english){
        return row.label+" · "+row.used+compactLabel(english," исп. / "," used / ")+row.remaining+
            compactLabel(english," ост."," left");
    }

    /** Formats the account snapshot for the chosen usage window in days. */
    static String format(JSONObject snapshot,int days){
        int window=days==7?7:30;
        JSONObject balance=snapshot.optJSONObject("balance");
        if(balance==null)return "Не удалось получить данные аккаунта.";
        StringBuilder out=new StringBuilder();
        if(snapshot.optBoolean("stale",false)){
            long fetched=snapshot.optLong("fetched_at_ms",0);
            String updated=fetched>0?date(java.time.Instant.ofEpochMilli(fetched).atOffset(java.time.ZoneOffset.UTC).toString()):"—";
            out.append("Данные устарели · обновлено ").append(updated).append('\n');
        }
        if(balance.has("plan")||balance.has("plan_ends_at")){
            out.append("Тариф · ").append(number(balance.opt("plan")));
            if(balance.has("plan_billing"))out.append(" · ").append(number(balance.opt("plan_billing")));
            out.append(" · до ").append(date(balance.opt("plan_ends_at"))).append('\n');
        }
        if(balance.has("spendable"))out.append("Доступные кредиты · ").append(number(balance.opt("spendable"))).append('\n');
        if(balance.has("permanent_credit"))out.append("Постоянные кредиты · ").append(number(balance.opt("permanent_credit"))).append('\n');
        JSONObject daily=balance.optJSONObject("daily");
        if(daily!=null){
            out.append("Дневные кредиты · ").append(number(daily.opt("remaining"))).append(" / ").append(number(daily.opt("limit")))
                .append(" · сброс ").append(date(daily.opt("resets_at"))).append('\n');
        }
        JSONObject key=balance.optJSONObject("key");
        if(key!=null){
            out.append("Лимит ключа · ").append(number(key.opt("daily_used"))).append(" / ").append(number(key.opt("daily_limit")));
            if(key.has("per_request_limit"))out.append(" · за запрос ").append(number(key.opt("per_request_limit")));
            if(key.has("use_permanent_credit"))out.append(" · постоянные ").append(key.optBoolean("use_permanent_credit")?"да":"нет");
            out.append('\n');
        }
        JSONObject free=balance.optJSONObject("free");
        if(free!=null){
            JSONObject hourly=free.optJSONObject("hourly");
            if(hourly!=null)out.append("Бесплатные · час · ").append(number(hourly.opt("remaining"))).append(" / ").append(number(hourly.opt("limit")))
                .append(" · восстановление ").append(date(hourly.opt("frees_at"))).append('\n');
            JSONObject four=free.optJSONObject("four_hour");
            if(four!=null)out.append("Бесплатные · 4 часа · ").append(number(four.opt("remaining"))).append(" / ").append(number(four.opt("limit")))
                .append(" · восстановление ").append(date(four.opt("frees_at"))).append('\n');
            JSONArray perModel=free.optJSONArray("per_model");
            if(perModel!=null)for(int i=0;i<perModel.length();i++){
                JSONObject model=perModel.optJSONObject(i);
                if(model==null)continue;
                String name=model.optString("model",model.optString("id","—"));
                out.append("Бесплатные · ").append(name);
                JSONObject modelHourly=model.optJSONObject("hourly");
                if(modelHourly!=null)out.append(" · час ").append(number(modelHourly.opt("remaining"))).append("/").append(number(modelHourly.opt("limit")))
                    .append(" · ").append(date(modelHourly.opt("frees_at")));
                JSONObject modelFour=model.optJSONObject("four_hour");
                if(modelFour!=null)out.append(" · 4ч ").append(number(modelFour.opt("remaining"))).append("/").append(number(modelFour.opt("limit")))
                    .append(" · ").append(date(modelFour.opt("frees_at")));
                out.append('\n');
            }
        }
        JSONObject usage=snapshot.optJSONObject("usage");
        if(usage!=null){
            String start=usage.optString("start",snapshot.optString("usage_start",""));
            String end=usage.optString("end",snapshot.optString("usage_end",""));
            out.append("Статистика за ").append(window).append(" дн.");
            if(!start.isEmpty()||!end.isEmpty())out.append(" · ").append(start).append(" — ").append(end);
            out.append('\n');
            JSONObject total=rangeTotal(usage,window);
            out.append(usageLine("Итого",total,true)).append('\n');
            JSONArray dailyDays=usage.optJSONArray("daily");
            if(dailyDays!=null){
                LocalDate reference=lastUsageDate(usage,dailyDays);
                LocalDate cutoff=reference==null?null:reference.minusDays(window-1L);
                for(int i=0;i<dailyDays.length();i++){
                    JSONObject day=dailyDays.optJSONObject(i);
                    if(day==null)continue;
                    LocalDate dayDate=parseDate(day.optString("date",""));
                    if(cutoff!=null&&dayDate!=null&&dayDate.isBefore(cutoff))continue;
                    out.append(usageLine(day.optString("date","—"),day,false));
                    JSONArray models=day.optJSONArray("models");
                    if(models!=null)for(int j=0;j<models.length();j++){
                        JSONObject model=models.optJSONObject(j);
                        if(model==null)continue;
                        out.append("\n  ").append(usageLine(model.optString("model",model.optString("id","—")),model,false).replace("\n  ","\n    "));
                    }
                    out.append('\n');
                }
            }
        }else if(snapshot.has("usage_error")){
            out.append("Статистика недоступна · ").append(number(snapshot.opt("usage_error"))).append('\n');
        }
        if(snapshot.has("balance_error")&&snapshot.optBoolean("stale",false)){
            out.append("Ошибка обновления баланса · ").append(number(snapshot.opt("balance_error"))).append('\n');
        }
        return out.toString().trim();
    }
}
