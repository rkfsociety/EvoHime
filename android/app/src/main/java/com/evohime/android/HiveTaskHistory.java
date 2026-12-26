package com.evohime.android;

import org.json.JSONArray;
import org.json.JSONObject;
import java.util.ArrayList;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;

/** Presentation of durable Hive schedules and exact run identities. No guessed
 * chat history, credentials or inferred publication outcomes. */
final class HiveTaskHistory {
    private HiveTaskHistory(){}
    static final class Group {
        final JSONObject schedule;
        final ArrayList<JSONObject> runs=new ArrayList<>();
        Group(JSONObject schedule){this.schedule=schedule;}
        JSONObject definition(){
            JSONObject def=schedule==null?null:schedule.optJSONObject("definition");
            if(def!=null)return def;
            for(JSONObject run:runs){def=run.optJSONObject("definition");if(def!=null)return def;}
            return null;
        }
    }
    static List<Group> groups(JSONArray schedules,JSONArray runs){
        LinkedHashMap<String,Group> current=new LinkedHashMap<>(),historical=new LinkedHashMap<>();
        if(schedules!=null)for(int i=0;i<schedules.length();i++){
            JSONObject row=schedules.optJSONObject(i);
            if(row==null||row.optJSONObject("definition")==null)continue;
            String id=row.optString("id","");
            if(!id.isEmpty()&&!current.containsKey(id))current.put(id,new Group(row));
        }
        ArrayList<JSONObject> ordered=new ArrayList<>();HashSet<String> seen=new HashSet<>();
        if(runs!=null)for(int i=0;i<runs.length();i++){
            JSONObject run=runs.optJSONObject(i);
            if(run!=null&&!run.optString("id","").isEmpty()&&seen.add(run.optString("id")))ordered.add(run);
        }
        // Newest start first, then last persisted observation; stable ties
        // preserve the backend order rather than inventing a sequence.
        ordered.sort((a,b)->{
            int cmp=Long.compare(runTime(b),runTime(a));
            return cmp!=0?cmp:Long.compare(b.optLong("last_event_at_ms"),a.optLong("last_event_at_ms"));
        });
        for(JSONObject run:ordered){
            String schedule=run.optString("schedule","");
            Group group=current.get(schedule);
            if(group==null){
                // Empty schedule IDs cannot merge unrelated legacy runs.
                String key=schedule.isEmpty()?"run:"+run.optString("id"):"schedule:"+schedule;
                group=historical.get(key);
                if(group==null){group=new Group(null);historical.put(key,group);}
            }
            group.runs.add(run);
        }
        ArrayList<Group> result=new ArrayList<>(current.values());result.addAll(historical.values());
        return result;
    }
    static boolean exactRun(JSONObject run,String id){
        return run!=null&&id!=null&&!id.isEmpty()&&id.equals(run.optString("id",""));
    }
    static long runTime(JSONObject run){
        long start=run.optLong("started_at_ms",0);
        return start>0?start:run.optLong("last_event_at_ms",0);
    }
    static boolean liveActivity(JSONObject run){
        return run!=null&&"running".equals(run.optString("state"))&&run.optBoolean("activity_live",false)&&
            run.optJSONObject("activity")!=null&&run.optJSONObject("activity").optJSONArray("events")!=null;
    }
    static boolean shouldPoll(boolean foreground,boolean detailVisible,String selectedRun,JSONObject snapshot){
        return foreground&&detailVisible&&exactRun(snapshot,selectedRun)&&active(snapshot.optString("state"));
    }
    static boolean active(String state){
        return "queued".equals(state)||"starting".equals(state)||"running".equals(state);
    }
    static boolean terminal(String state){
        return "blocked".equals(state)||"completed".equals(state)||"cancelled".equals(state)||"failed".equals(state);
    }
    static String status(String state,boolean en){
        switch(state){
            case "queued":return en?"Queued":"В очереди";
            case "starting":return en?"Starting":"Запуск";
            case "running":return en?"Running":"Выполняется";
            case "blocked":return en?"Blocked":"Требуется внимание";
            case "completed":return en?"Completed":"Завершён";
            case "cancelled":return en?"Stopped":"Остановлен";
            case "failed":return en?"Failed":"Ошибка";
            default:return en?"Status unavailable":"Статус недоступен";
        }
    }
    static String interval(long millis,boolean en){
        if(millis<=0)return "";
        if(millis%86400000L==0)return en?"Every "+millis/86400000L+" d":"Каждые "+millis/86400000L+" сут.";
        if(millis%3600000L==0)return en?"Every "+millis/3600000L+" h":"Каждые "+millis/3600000L+" ч";
        if(millis%60000L==0)return en?"Every "+millis/60000L+" min":"Каждые "+millis/60000L+" мин";
        return "";
    }
    static String activePhase(String phase,boolean en){
        switch(phase){
            case "model":return en?"Waiting for model response":"Ожидание ответа модели";
            case "tool":return en?"Executing a tool":"Выполняется инструмент";
            case "tool_completed":return en?"Tool returned a result":"Получен результат инструмента";
            case "tool_blocked":return en?"Tool was restricted or failed":"Инструмент ограничен или вернул ошибку";
            case "partial":return en?"Partial result":"Частичный результат";
            case "publication_readback":return en?"Verifying published files":"Проверяются опубликованные файлы";
            case "publication_ci":return en?"Checking CI results":"Проверяются результаты CI";
            default:return "";
        }
    }
    static String activityLabel(JSONObject event,boolean en){
        String name;
        switch(event.optString("kind","")){
            case "model":name=en?"Model request":"Запрос к модели";break;
            case "tool_start":name=en?"Tool started":"Запуск инструмента";break;
            case "tool_ok":name=en?"Tool completed":"Инструмент выполнен";break;
            case "tool_error":name=en?"Tool failed":"Ошибка инструмента";break;
            case "tool_limited":name=en?"Tool restricted":"Инструмент ограничен";break;
            case "tool_restored":name=en?"Tool access restored":"Доступ к инструменту восстановлен";break;
            case "tool_skipped":name=en?"Tool skipped":"Инструмент пропущен";break;
            case "budget":name=en?"Budget limit":"Ограничение бюджета";break;
            case "budget_expanded":name=en?"Budget expanded":"Бюджет расширен";break;
            case "partial":name=en?"Partial outcome":"Частичный результат";break;
            case "diagnostic":name=en?"Recorded diagnostic":"Диагностическое событие";break;
            default:name=en?"Recorded activity":"Записанное действие";
        }
        // Native provides only the allowed tool identifier. It is shown in
        // run detail, never as fabricated output or a main card identifier.
        String tool=event.optString("tool","");
        if(tool.matches("[A-Za-z0-9_.-]{1,80}"))name+=" · "+tool;
        String reason=event.optString("reason","");
        switch(reason){
            case "github_invalid_path":return name+" · "+(en?"Invalid repository path":"Некорректный путь в репозитории");
            case "tool_not_allowed":return name+" · "+(en?"Tool not permitted":"Нет разрешения на инструмент");
            case "task_strategy_changed":return name+" · "+(en?"Strategy changed":"Стратегия изменена");
            default:return name;
        }
    }
    static String errorDescription(String code,boolean en){
        if(code==null||code.isEmpty())return "";
        String known=ChatFailureText.describeHivePublication(code,en);
        if(!known.equals(code))return known;
        switch(code){
            case "publication_not_performed":return en?"Publication was requested but not performed.":"Публикация запрошена, но не выполнена.";
            case "tool_failed":return en?"A required tool failed.":"Обязательный инструмент завершился ошибкой.";
            case "unpublished_incomplete_plan":return en?"The plan was not completed; changes were not published.":"План не завершён; изменения не опубликованы.";
            default:return en?"The run reported an error. Its precise cause is not available here.":"Запуск сообщил об ошибке. Точная причина здесь недоступна.";
        }
    }
}
