package com.evohime.android;

import android.content.Context;
import java.io.*;
import java.nio.charset.StandardCharsets;

/** Private, bounded diagnostic events. Never accepts arbitrary log messages. */
final class DiagnosticLog {
    static final int EXPORT_REQUEST=6041;
    private static final long LIMIT=2*1024*1024;
    private static File root;
    enum Event {
        APP_OPEN, CORE_OK, CORE_ERROR, MODULE_OK, MODULE_ERROR, CHAT_START, CHAT_OK, CHAT_ERROR,
        MEMORY_OK, MEMORY_ERROR, UPDATE_CHECK, UPDATE_CHECK_ERROR, APK_HTTP, APK_ROUTE, APK_REDIRECT, APK_EXPECTED_BYTES,
        APK_CONTENT_LENGTH, APK_RECEIVED_BYTES, APK_VERIFIED, APK_ERROR, INSTALL_ERROR, JAVA_CRASH,
        BACKGROUND_START, BACKGROUND_STOP, BACKGROUND_UNAVAILABLE, BACKGROUND_TIMEOUT,
        LITEROUTER_ACCOUNT_OK, LITEROUTER_ACCOUNT_ERROR
    }
    private DiagnosticLog(){}
    static synchronized void initialize(Context context){
        if(root!=null)return;
        root=context.getFilesDir();
        Thread.UncaughtExceptionHandler previous=Thread.getDefaultUncaughtExceptionHandler();
        Thread.setDefaultUncaughtExceptionHandler((thread,error)->{
            try{record(Event.JAVA_CRASH,0); recordException(error);}finally{
                if(previous!=null)previous.uncaughtException(thread,error);
            }
        });
    }
    static synchronized void record(Event event,long value){
        writeEvent(event.name(),value);
    }
    static synchronized void updateEvent(AndroidReleaseDiscovery.Source source,AndroidReleaseDiscovery.Stage stage,long value){
        writeEvent("UPDATE_"+source.name()+"_"+stage.name(),value);
    }
    private static void writeEvent(String code,long value){
        if(root==null)return;
        File file=new File(root,"android-ui-diagnostics.log");
        try(FileOutputStream output=new FileOutputStream(file,file.length()<LIMIT)){
            output.write((System.currentTimeMillis()+" "+code+" "+value+"\n").getBytes(StandardCharsets.UTF_8));
        }catch(IOException|RuntimeException ignored){}
    }
    static String line(long time,Event event,long value){return time+" "+event.name()+" "+value+"\n";}
    // Match only application-owned fixed messages. Never persist exception text.
    static int apkError(Throwable error){
        String text=error.getMessage();
        if("Размер APK не совпадает с метаданными".equals(text))return 1;
        if("Контрольная сумма SHA-256 не совпадает".equals(text))return 2;
        if("Пакет или версия APK не совпадает".equals(text))return 3;
        if("Подпись APK не совпадает".equals(text))return 4;
        if(error instanceof java.net.SocketTimeoutException)return 5;
        return 0;
    }
    // Exception messages and thread names can contain credentials. Retain only types and frames.
    static String exceptionDetails(Throwable error){
        StringBuilder text=new StringBuilder();
        java.util.Set<Throwable> seen=java.util.Collections.newSetFromMap(new java.util.IdentityHashMap<>());
        for(Throwable current=error;current!=null&&seen.size()<8&&seen.add(current);current=current.getCause()){
            text.append(current.getClass().getName()).append("\n");
            StackTraceElement[] frames=current.getStackTrace();
            for(int i=0;i<Math.min(frames.length,48);i++){
                StackTraceElement f=frames[i];
                text.append("  at ").append(f.getClassName()).append(".").append(f.getMethodName())
                    .append(" (line ").append(f.getLineNumber()).append(")\n");
            }
        }
        // JVM-generated names may contain punctuation. Keep only identifier characters.
        return text.toString().replaceAll("[^a-zA-Z0-9_.$() /\n-]","?");
    }
    static synchronized void recordException(Throwable error){
        if(root==null||error==null)return;
        File file=new File(root,"android-exceptions.log");
        try(FileOutputStream output=new FileOutputStream(file,file.length()<LIMIT)){
            String encoded=java.util.Base64.getEncoder().encodeToString(exceptionDetails(error).getBytes(StandardCharsets.UTF_8));
            output.write((System.currentTimeMillis()+" "+encoded+"\n").getBytes(StandardCharsets.UTF_8));
        }catch(IOException|RuntimeException ignored){}
    }
    static void export(File directory,OutputStream out) throws IOException {
        export(directory,out,0);
    }
    static synchronized void export(File directory,OutputStream out,long since) throws IOException {
        String header="# Системные журналы EvoHime\n\nEvoHime Android "+BuildConfig.VERSION_NAME+"\nAndroid SDK "+android.os.Build.VERSION.SDK_INT+
            "\nВремя экспорта (UTC): "+java.time.Instant.now()+
            "\nДиагностика: время UTC · источник · событие · значение. HTTP 0 означает неизвестный статус.\n"+
            "Журнал содержит сохранённые технические события. Тексты запросов, ответы и ключи API исключены.\n"+
            "R/A — псевдонимы запуска и агента внутри этого экспорта. Старые события без R/A не связаны с конкретным запуском; старые task_metric и agent_task_metric могли дублироваться. Незавершённое или обрезанное событие не доказывает исход.\n\n";
        out.write(header.getBytes(StandardCharsets.UTF_8));
        java.util.List<ExportEvent> events=new java.util.ArrayList<>();
        readEvents(directory,"android-ui-diagnostics.log","UI",events,since);
        readEvents(directory,"android-native-diagnostics.log","Core",events,since);
        events.sort(java.util.Comparator.comparingLong(event->event.time));
        ExportAliases aliases=new ExportAliases();
        for(ExportEvent event:events)aliases.observe(event);
        out.write(aliases.summary().getBytes(StandardCharsets.UTF_8));
        out.write("\n## Хронология UTC\n\n".getBytes(StandardCharsets.UTF_8));
        for(ExportEvent event:events)out.write(formatEvent(event,aliases).getBytes(StandardCharsets.UTF_8));
        File exceptions=new File(directory,"android-exceptions.log");
        if(exceptions.isFile()){
            out.write("\n## Исключения Android\n\n".getBytes(StandardCharsets.UTF_8));
            try(BufferedReader reader=new BufferedReader(new InputStreamReader(new FileInputStream(exceptions),StandardCharsets.UTF_8))){
                String line;
                while((line=reader.readLine())!=null){
                    String[] fields=line.split(" ",2);
                    if(fields.length!=2||line.length()>100000)continue;
                    try{
                        long time=Long.parseLong(fields[0]);
                        if(time<since)continue;
                        byte[] decoded=java.util.Base64.getDecoder().decode(fields[1]);
                        out.write((java.time.Instant.ofEpochMilli(time)+"\n\n    "+new String(decoded,StandardCharsets.UTF_8).trim().replace("\n","\n    ")+"\n\n").getBytes(StandardCharsets.UTF_8));
                    }catch(IllegalArgumentException ignored){}
                }
            }
        }
        out.flush();
    }
    private static final class ExportEvent{
        final long time,value,run,agent;final String source,code;
        ExportEvent(long time,String source,String code,long value,long run,long agent){
            this.time=time;this.source=source;this.code=code;this.value=value;this.run=run;this.agent=agent;
        }
    }
    private static final class ExportAliases{
        final java.util.Map<Long,Integer> runs=new java.util.LinkedHashMap<>();
        final java.util.Map<Long,java.util.Map<Long,Integer>> agents=new java.util.HashMap<>();
        final java.util.Map<Long,RunEvidence> evidence=new java.util.LinkedHashMap<>();
        void observe(ExportEvent event){
            if(event.run==0||event.agent==0)return;
            label(event);
            RunEvidence run=evidence.computeIfAbsent(event.run,k->new RunEvidence());
            if("run_started".equals(event.code))run.started=true;
            else if("run_outcome".equals(event.code))run.terminal=event.value;
            else if("agent_started".equals(event.code)){
                run.startedAgents.add(event.agent);
                run.openAgents.add(event.agent);
                run.peak=Math.max(run.peak,run.openAgents.size());
            }else if("agent_outcome".equals(event.code)){
                run.terminalAgents.add(event.agent);
                run.openAgents.remove(event.agent);
            }
        }
        String summary(){
            if(evidence.isEmpty())return "";
            StringBuilder result=new StringBuilder("## Наблюдаемые запуски\n\n"+
                "Пик — только число одновременно начатых и ещё не завершённых в журнале специалистов, не число параллельных API-запросов. При обрезке или неполном периоде точная параллельность неизвестна.\n\n");
            for(java.util.Map.Entry<Long,RunEvidence> entry:evidence.entrySet()){
                RunEvidence run=entry.getValue();
                result.append("- R").append(runs.get(entry.getKey())).append(": начало ").append(run.started?"есть":"не наблюдалось")
                    .append(", исход ").append(run.terminal==null?"не наблюдался":outcome(run.terminal))
                    .append(", специалистов начато ").append(run.startedAgents.size())
                    .append(", исходов ").append(run.terminalAgents.size())
                    .append(", наблюдаемый пик ").append(run.startedAgents.isEmpty()?"неизвестен":Integer.toString(run.peak))
                    .append("\n");
            }
            return result.toString();
        }
        String label(ExportEvent event){
            if(event.run==0||event.agent==0)return "";
            int run=runs.computeIfAbsent(event.run,k->runs.size()+1);
            java.util.Map<Long,Integer> scoped=agents.computeIfAbsent(event.run,k->new java.util.LinkedHashMap<>());
            int agent=scoped.computeIfAbsent(event.agent,k->scoped.size()+1);
            return " · R"+run+"/A"+agent;
        }
    }
    private static final class RunEvidence {
        boolean started;
        Long terminal;
        int peak;
        final java.util.Set<Long> startedAgents=new java.util.HashSet<>();
        final java.util.Set<Long> terminalAgents=new java.util.HashSet<>();
        final java.util.Set<Long> openAgents=new java.util.HashSet<>();
    }
    private static String outcome(long value){
        if(value==0)return "выполнено";
        if(value==1)return "частично";
        if(value==2)return "ошибка";
        if(value==3)return "тайм-аут";
        if(value==4)return "отменено";
        if(value==5)return "заблокировано";
        if(value==6)return "прервано";
        return "неизвестно";
    }
    static String describe(String code,long value){
        for(AndroidReleaseDiscovery.Source source:AndroidReleaseDiscovery.Source.values()){
            String prefix="UPDATE_"+source.name()+"_";
            if(!code.startsWith(prefix))continue;
            String route=source==AndroidReleaseDiscovery.Source.RELEASE_API?"GitHub API":
                source==AndroidReleaseDiscovery.Source.RELEASE_JSON?"latest.json":"GitHub API asset";
            String stage=code.substring(prefix.length());
            switch(stage){
                case "HTTP":return "Обновление · "+route+" · HTTP "+value;
                case "REDIRECT":return "Обновление · "+route+" · перенаправление "+value;
                case "FALLBACK":return "Обновление · резервный маршрут "+route;
                case "OK":return "Обновление · "+route+" · проверка успешна";
                case "DURATION_MS":return "Обновление · "+route+" · "+value+" мс";
                case "EXCEPTION":return "Обновление · "+route+" · исключение "+
                    (value==1?"тайм-аут":value==2?"DNS":value==3?"TLS":value==4?"JSON":value==5?"ввод-вывод":"другое");
                case "INVALID":return "Обновление · "+route+" · метаданные отклонены";
            }
        }
        switch(code){
            case "APP_OPEN":return "Запуск приложения · Android SDK "+value;
            case "CORE_OK":return "Ядро доступно";
            case "MODULE_OK":return "Модули доступны";
            case "CORE_ERROR":return "Ошибка ядра · код "+value;
            case "MODULE_ERROR":return "Ошибка модулей · код "+value;
            case "CHAT_START":return "Начало задачи · флаги инструментов/сети "+value;
            case "CHAT_OK":return "Ответ сохранён";
            case "CHAT_ERROR":return "Запрос завершился ошибкой";
            case "BACKGROUND_START":return "Фоновая служба запущена · задач "+value;
            case "BACKGROUND_STOP":return "Фоновая служба остановлена · задач "+value;
            case "BACKGROUND_UNAVAILABLE":return "Фоновая защита недоступна · код "+value;
            case "BACKGROUND_TIMEOUT":return "Лимит фоновой службы Android · задач "+value;
            case "run_started":return "Начало запуска · "+(value==1?"Королева по расписанию":value==2?"Команда специалистов":"неизвестный тип");
            case "agent_started":return "Начало работы агента · "+(value==1?"аналитик":value==2?"стратег":value==3?"ревьюер":"неизвестная роль");
            case "run_outcome":return "Исход запуска · "+outcome(value);
            case "agent_outcome":return "Исход агента · "+outcome(value);
            case "provider_request":return "Запрос к модели №"+(value+1);
            case "provider_response":return "Ответ модели · инструментов "+value;
            case "provider_api":return "Ошибка API провайдера · "+(value==0?"HTTP-статус неизвестен":"HTTP "+value);
            case "provider_timeout":return "Тайм-аут провайдера";
            case "provider_unreachable":return "Провайдер недоступен";
            case "provider_context_length_exceeded":return "Превышено окно контекста";
            case "provider_rate_limited":return "Ограничение частоты запросов";
            case "provider_quota_exhausted":return "Исчерпан лимит или баланс провайдера";
            case "provider_auth_rejected":return "Провайдер отклонил авторизацию";
            case "provider_empty_response":return "Модель вернула пустой ответ";
            case "chat_timeout":return "Истекло время выполнения задачи";
            case "tool_success":return "Инструмент выполнен · вызов "+value;
            case "github_base_required":return "GitHub: требуется базовый SHA · вызов "+value;
            case "github_invalid_range":return "GitHub: неверный диапазон файла · вызов "+value;
            case "github_invalid_ref":return "GitHub: неверная ссылка Git · вызов "+value;
            case "APK_HTTP":return "Скачивание обновления · HTTP "+value;
            case "APK_ROUTE":return "Скачивание обновления · "+(value==2?"GitHub API":"ссылка релиза");
            case "APK_REDIRECT":return "Скачивание обновления · перенаправление "+value;
            case "APK_VERIFIED":return "Проверка APK · результат "+value;
            case "APK_ERROR":return "Ошибка APK · "+(value==1?"размер":value==2?"SHA-256":value==3?"пакет/версия":value==4?"подпись":value==5?"тайм-аут":"прочее");
            default:
                if(code.startsWith("tool_start_"))return "Инструмент · вызов "+value;
                if(code.startsWith("agent_tool_"))return "Инструмент агента · вызов "+value;
                if(code.startsWith("agent_"))return "Событие агента · "+value;
                if(code.startsWith("tool_error_"))return "Ошибка инструмента · вызов "+value;
                if(code.equals("model_duration_ms")||code.equals("tool_completed_ms")||code.equals("tool_failed_ms"))return "Длительность · "+value+" мс";
                if(code.startsWith("model_")&&code.endsWith("_tokens"))return "Токены модели · "+value;
                return "Техническое событие";
        }
    }
    private static String formatEvent(ExportEvent event,ExportAliases aliases){
        return "- "+java.time.Instant.ofEpochMilli(event.time)+" · "+event.source+aliases.label(event)+" · "+describe(event.code,event.value)+" ["+event.code+" "+event.value+"]\n";
    }
    private static void readEvents(File directory,String name,String source,java.util.List<ExportEvent> events,long since) throws IOException {
        File file=new File(directory,name);
        if(!file.isFile())return;
        try(InputStream in=new FileInputStream(file);ByteArrayOutputStream data=new ByteArrayOutputStream()){
            byte[] buffer=new byte[4096];int n;long remaining=LIMIT+512;
            while(remaining>0&&(n=in.read(buffer,0,(int)Math.min(buffer.length,remaining)))!=-1){data.write(buffer,0,n);remaining-=n;}
            for(String line:data.toString("UTF-8").split("\\n")){
                // The old format remains valid. Only Core accepts the optional
                // two positive diagnostic tokens; never copy them to the report.
                if(line.matches("[0-9]{1,20} [a-zA-Z0-9_]{1,80} -?[0-9]{1,20}( [0-9]{1,19} [0-9]{1,19})?")){
                    String[] fields=line.split(" ");
                    try{
                        long time=Long.parseLong(fields[0]),run=0,agent=0;
                        if(fields.length==5){
                            if(!"Core".equals(source))continue;
                            run=Long.parseLong(fields[3]);agent=Long.parseLong(fields[4]);
                            if(run<=0||agent<=0)continue;
                        }
                        if(time>=since)events.add(new ExportEvent(time,source,fields[1],Long.parseLong(fields[2]),run,agent));
                    }catch(NumberFormatException ignored){}
                }
            }
        }
    }
}
