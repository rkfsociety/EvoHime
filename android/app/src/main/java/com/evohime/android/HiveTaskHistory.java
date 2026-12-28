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
            if(schedule!=null)return schedule.optJSONObject("definition");
            for(JSONObject run:runs){JSONObject def=run.optJSONObject("definition");if(def!=null)return def;}
            return null;
        }
    }
    static List<Group> groups(JSONArray schedules,JSONArray runs){
        LinkedHashMap<String,Group> current=new LinkedHashMap<>(),historical=new LinkedHashMap<>();
        if(schedules!=null)for(int i=0;i<schedules.length();i++){
            JSONObject row=schedules.optJSONObject(i);
            if(row==null)continue;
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
    static final String HISTORY_ONLY="history_only", NEW_PER_RUN="new_per_run", SHARED="shared";
    static String chatMode(JSONObject definition){
        if(definition==null)return "";
        String mode=definition.has("chat_mode")?definition.optString("chat_mode",""):HISTORY_ONLY;
        return HISTORY_ONLY.equals(mode)||NEW_PER_RUN.equals(mode)||SHARED.equals(mode)?mode:"";
    }
    static String chatModeLabel(String mode,boolean en){
        if(NEW_PER_RUN.equals(mode))return en?"A new chat for each run":"Новый чат для каждого запуска";
        if(SHARED.equals(mode))return en?"One chat for all runs":"Один чат для всех запусков";
        if(HISTORY_ONLY.equals(mode))return en?"Legacy: no chat":"Прежний режим: без чата";
        return en?"Chat mode unavailable":"Режим чата недоступен";
    }
    static String selectedChatMode(int position){return position==0?NEW_PER_RUN:position==1?SHARED:"";}
    static int chatModePosition(String mode){return SHARED.equals(mode)?1:0;}
    static boolean validScheduledChatId(String id){
        return id!=null&&!ChatCatalog.isPersonalChat(id)&&!AssistantPrompt.CHAT_ID.equals(id)&&id.matches("android-chat-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}");
    }
    static boolean validTurnId(String id){return id!=null&&!id.isEmpty()&&id.length()<=64&&id.matches("[A-Za-z0-9_-]+");}
    enum HistoryReuse { REBUILD, KEEP, OPEN_ANCHOR }
    static HistoryReuse historyReuse(boolean quiet,boolean ready,boolean unchanged,String anchor){
        if(!quiet||!ready||!unchanged)return HistoryReuse.REBUILD;
        // A direct link may have arrived while this exact snapshot was loading.
        // Consume its turn even if no message needs to be rendered again.
        return validTurnId(anchor)?HistoryReuse.OPEN_ANCHOR:HistoryReuse.KEEP;
    }
    static final class ScheduledChat {
        final String id,project,title,turn;
        final long updatedAt;
        final boolean running;
        ScheduledChat(String id,String project,String title,String turn,long updatedAt){
            this(id,project,title,turn,updatedAt,false);
        }
        ScheduledChat(String id,String project,String title,String turn,long updatedAt,boolean running){
            this.id=id;this.project=project;this.title=title;this.turn=turn;this.updatedAt=updatedAt;this.running=running;
        }
        // Real activity may change while the durable catalog timestamp stays unchanged.
        // Never treat polling as a new observation, or reread an inactive hidden chat.
        boolean shouldRefresh(long observedAt,boolean wasRunning,boolean visible,boolean ready){
            return visible&&updatedAt>=observedAt&&(updatedAt>observedAt||running||wasRunning||!ready);
        }
    }
    static List<ScheduledChat> scheduledChats(JSONObject snapshot){
        JSONArray rows=snapshot==null?null:snapshot.optJSONArray("scheduled_chats");
        LinkedHashMap<String,ScheduledChat> result=new LinkedHashMap<>();HashSet<String> conflicts=new HashSet<>();
        if(rows!=null)for(int i=0;i<rows.length();i++){
            JSONObject row=rows.optJSONObject(i);if(row==null)continue;
            String id=row.optString("chat_id",""),project=row.optString("project",""),title=ChatTitle.clean(row.optString("title",""));
            String turn=row.optString("latest_turn_id","");long updated=row.optLong("updated_at_ms",0);
            if(!validScheduledChatId(id)||project.isEmpty()||title.isEmpty()||updated<=0)continue;
            if(!validTurnId(turn))turn="";
            boolean running=Boolean.TRUE.equals(row.opt("running"));
            ScheduledChat item=new ScheduledChat(id,project,title,turn,updated,running),old=result.get(id);
            if(old!=null&&(!old.project.equals(project)||!old.title.equals(title)||old.updatedAt!=updated||!old.turn.equals(turn)||old.running!=running))conflicts.add(id);
            else result.put(id,item);
        }
        for(String id:conflicts)result.remove(id);
        return new ArrayList<>(result.values());
    }
    static String runChatId(JSONObject run){
        String id=run==null?"":run.optString("chat_id","");
        return validScheduledChatId(id)?id:"";
    }
    static String runChatTurn(JSONObject run){
        String id=run==null?"":run.optString("chat_turn_id","");
        return !runChatId(run).isEmpty()&&validTurnId(id)?id:"";
    }
    static String sharedChatId(JSONObject schedule){
        String id=schedule==null?"":schedule.optString("shared_chat_id","");
        return validScheduledChatId(id)?id:"";
    }
    private static String knownStopReason(String reason,boolean en){
        switch(reason==null?"":reason){
            case "unpublished_no_effect":case "publication_no_effect":
                return en?"Stopped: no successful implementation action; no changes were published.":"Остановлено: нет успешных действий по реализации; изменения не опубликованы.";
            case "no_effect":case "task_no_effect_stop":
                return en?"Stopped: no verified progress":"Остановлено: нет подтверждённого прогресса";
            case "stalled":case "task_stalled_stop":
                return en?"Stopped: repeated actions without progress":"Остановлено: повторные действия без прогресса";
            case "rounds":return en?"Model round limit reached":"Достигнут лимит раундов модели";
            case "calls":return en?"Tool call limit reached":"Достигнут лимит вызовов инструментов";
            case "output":return en?"Result size limit reached":"Достигнут лимит объёма результатов";
            case "preflight_ci_pending":
                return en?"Deferred: checks for the current commit are still running.":"Отложено: проверки текущего коммита ещё выполняются.";
            case "preflight_ci_untriggered":
                return en?"Deferred: workflows exist, but no run for the current commit was observed.":"Отложено: сценарии CI есть, но запуск для текущего коммита не обнаружен.";
            case "preflight_ci_inconclusive":
                return en?"Deferred: finished checks do not prove required success.":"Отложено: завершённые проверки не подтверждают необходимый успех.";
            case "preflight_ci_unknown":
                return en?"Deferred: checks for the current commit could not be verified.":"Отложено: не удалось проверить CI текущего коммита.";
            case "preflight_unchanged_blocked":
                return en?"Deferred: repeated attempts on the same basis produced no effect.":"Отложено: повторные попытки на тех же исходных данных не дали результата.";
            case "provider_cooldown":
                return en?"Deferred: waiting for the provider limit; no new model request was started.":"Отложено: ожидание лимита провайдера; новый запрос к модели не начат.";
            case "previous_publication_unverified":
                return en?"Deferred: the preceding publication is not independently verified.":"Отложено: предыдущая публикация не подтверждена независимой проверкой.";
            case "preflight_repair_evidence_unavailable":
                return en?"Deferred: evidence needed to repair failed checks is unavailable.":"Отложено: нет подтверждённых данных для исправления упавших проверок.";
            case "github_repair_basis_changed":
                return en?"Stopped: the check state changed; verify it again before attempting repair.":"Остановлено: состояние проверок изменилось. Перед исправлением нужна повторная проверка.";
            case "github_repair_basis_unavailable":
                return en?"Stopped: could not reconfirm the state of checks before repair publication.":"Остановлено: не удалось повторно подтвердить состояние проверок перед публикацией исправления.";
            default:return "";
        }
    }
    static String stopReason(JSONObject run,boolean en){
        if(run==null)return "";
        JSONObject activity=run.optJSONObject("activity"),outcome=run.optJSONObject("outcome");
        // A durable typed publication/preflight outcome is more precise than
        // its general execution stop. Do not recover a reason from model prose.
        String reason=knownStopReason(outcome==null?"":outcome.optString("error",""),en);
        if(!reason.isEmpty())return reason;
        reason=knownStopReason(run.optString("stop_reason",""),en);
        if(!reason.isEmpty())return reason;
        return knownStopReason(activity==null?"":activity.optString("stop_reason",""),en);
    }
    static final class ChatTarget {
        final String project,id,turn;
        ChatTarget(String project,String id,String turn){this.project=project;this.id=id;this.turn=turn;}
    }
    private static long exactChatModeEpoch(JSONObject value){
        Object epoch=value==null?null:value.opt("chat_mode_epoch");
        // Backend writes integral JSON numbers; do not coerce strings, null
        // or fractional values into a current occurrence identity.
        if(!(epoch instanceof Integer)&&!(epoch instanceof Long))return -1;
        long number=((Number)epoch).longValue();
        return number<0?-1:number;
    }
    static ChatTarget preferredChat(Group group){
        if(group==null||group.schedule==null)return null;
        JSONObject definition=group.definition();
        if(definition==null)return null;
        String project=definition.optString("project",""),mode=chatMode(definition);
        if(project.isEmpty())return null;
        if(SHARED.equals(mode)){
            String shared=sharedChatId(group.schedule);
            if(shared.isEmpty())return null;
            for(JSONObject run:group.runs)if(shared.equals(runChatId(run)))return new ChatTarget(project,shared,runChatTurn(run));
            return new ChatTarget(project,shared,"");
        }
        if(NEW_PER_RUN.equals(mode)){
            // Mode changes are not a new task revision. A matching historical
            // mode alone is therefore insufficient (A → B → A before B ran).
            // Require the backend's explicit frozen epoch (zero is a valid
            // initial epoch; absent/null is legacy or unverified).
            long epoch=exactChatModeEpoch(group.schedule);
            if(epoch<0)return null;
            for(JSONObject run:group.runs){
                if(exactChatModeEpoch(run)!=epoch)continue;
                JSONObject historical=run.optJSONObject("definition");
                String frozen=run.has("chat_mode")?run.optString("chat_mode",""):chatMode(historical);
                if(!NEW_PER_RUN.equals(frozen)||historical==null||!project.equals(historical.optString("project","")))continue;
                if(historical.has("chat_mode")&&!NEW_PER_RUN.equals(chatMode(historical)))continue;
                if(historical.has("chat_mode_epoch")&&exactChatModeEpoch(historical)!=epoch)continue;
                String id=runChatId(run),turn=runChatTurn(run);
                if(!id.isEmpty()&&!turn.isEmpty())return new ChatTarget(project,id,turn);
            }
        }
        return null;
    }
    static String titlePreview(String text){
        String clean=text==null?"":text.trim().replaceAll("\\s+"," ");
        if(clean.length()<=80)return clean;
        int end=79;if(Character.isHighSurrogate(clean.charAt(end-1)))end--;
        return clean.substring(0,end).trim()+"…";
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
            case "provider_wait":return en?"Waiting for provider rate limit":"Ожидание ограничения частоты запросов";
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
        String provider=providerFailure(reason,en);
        if(!provider.isEmpty()){
            int http=event.optInt("http_status",0);
            return name+" · "+provider+(http>=100&&http<=599?" · HTTP "+http:"");
        }
        String stop=knownStopReason(reason,en);
        if(!stop.isEmpty())return stop;
        switch(reason){
            case "provider_rate_retry_wait_s":
                int seconds=event.optInt("wait_seconds",0);
                return name+" · "+(en?"Waiting before retry":"Ожидание перед повтором")+(seconds>=60&&seconds<=120?" · "+seconds+(en?" s":" с"):"");
            case "provider_rate_retry_attempt":
                return name+" · "+(en?"Same model request retried once":"Один повтор того же запроса к модели");
            case "github_invalid_path":return name+" · "+(en?"Invalid repository path":"Некорректный путь в репозитории");
            case "tool_not_allowed":return name+" · "+(en?"Tool not permitted":"Нет разрешения на инструмент");
            case "task_strategy_changed":return name+" · "+(en?"Strategy changed":"Стратегия изменена");
            default:return name;
        }
    }
    private static String providerFailure(String code,boolean en){
        final String prefix="Ошибка провайдера: ";
        if(code.startsWith(prefix))code=code.substring(prefix.length());
        switch(code){
            case "provider_rate_limited":return en?"Provider request rate limited.":"Провайдер ограничил частоту запросов.";
            case "provider_quota_exhausted":return en?"Provider quota exhausted.":"Квота провайдера исчерпана.";
            case "provider_timeout":return en?"Provider request timed out.":"Истекло время ожидания провайдера.";
            case "provider_unreachable":return en?"Provider unreachable.":"Провайдер недоступен по сети.";
            case "provider_transport":return en?"Provider connection error.":"Ошибка соединения с провайдером.";
            case "provider_stream":return en?"Provider response stream failed.":"Ошибка потока ответа провайдера.";
            case "provider_configuration":return en?"Provider configuration error.":"Ошибка конфигурации провайдера.";
            case "provider_context_length_exceeded":return en?"Provider context limit exceeded.":"Превышен размер контекста провайдера.";
            case "provider_model_not_found":return en?"Selected model was not found.":"Выбранная модель не найдена.";
            case "provider_auth_rejected":return en?"Provider rejected authorization.":"Провайдер отклонил авторизацию.";
            case "provider_unavailable":return en?"Provider unavailable.":"Провайдер недоступен.";
            case "provider_request_rejected":return en?"Provider rejected the request.":"Провайдер отклонил запрос.";
            case "provider_api":return en?"Provider API error.":"Ошибка API провайдера.";
            default:return "";
        }
    }
    static String errorDescription(String code,boolean en){
        if(code==null||code.isEmpty())return "";
        String provider=providerFailure(code,en);
        if(!provider.isEmpty())return provider;
        String stop=knownStopReason(code,en);
        if(!stop.isEmpty())return stop;
        String known=ChatFailureText.describeHivePublication(code,en);
        if(!known.equals(code))return known;
        switch(code){
            case "publication_not_performed":return en?"Publication was requested but not performed.":"Публикация запрошена, но не выполнена.";
            case "tool_failed":return en?"A required tool failed.":"Обязательный инструмент завершился ошибкой.";
            case "publication_tool_failed":return en?"A publishing tool failed.":"Инструмент подготовки публикации завершился ошибкой.";
            case "task_timeout":return en?"Task time limit reached.":"Достигнут лимит времени задачи.";
            case "cancelled_by_system":return en?"Android stopped the current run.":"Android остановил текущий запуск.";
            case "github_scope_mismatch":return en?"Project GitHub access changed.":"Изменился доступ проекта к GitHub.";
            case "publication_preflight_failed":return en?"Publication checks failed.":"Предварительная проверка публикации не пройдена.";
            case "publication_busy":return en?"Another publication is in progress.":"Уже выполняется другая публикация.";
            case "unpublished_incomplete_plan":return en?"The plan was not completed; changes were not published.":"План не завершён; изменения не опубликованы.";
            default:return en?"The run reported an error. Its precise cause is not available here.":"Запуск сообщил об ошибке. Точная причина здесь недоступна.";
        }
    }
}
