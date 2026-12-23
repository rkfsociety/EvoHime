package com.evohime.android;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/** A bounded projection of actual native events, owned by a single visible turn. */
final class ChatActivityTrace {
    private static final int MAX_ROWS=160,MAX_REASONING_ROWS=12;
    private int reasoningRows,omittedRows;
    private final ArrayList<String> rows=new ArrayList<>();
    private String current="Подготовка контекста";
    private int calls, rounds, running=-1;
    private boolean finished, failed, limited, prepared, partial;

    void accept(String kind,String detail){
        if(finished||kind==null)return;
        if(detail==null)detail="";
        switch(kind){
            case "reads_restored":
                if(detail.matches("[1-9][0-9]?")){current="Восстановлен контекст GitHub";append(current+" · "+detail);}
                break;
            case "attempt_resumed":
                if(running>=0&&running<rows.size())rows.set(running,rows.get(running).replace("Выполняется · ","Прервано · "));
                running=-1;limited=false;prepared=false;partial=false;current="Возобновление задачи";append(current);break;
            case "model":
                rounds++;current=rounds==1?"Ожидание модели":"Анализ результатов";
                append(current);break;
            case "pacing":
                current="Возможное ожидание лимита запросов";append(current);break;
            case "reasoning":
                if(!detail.trim().isEmpty()&&reasoningRows<MAX_REASONING_ROWS){reasoningRows++;append("Размышления модели\n"+detail);}break;
            case "tool_start":
                calls++;current=toolLabel(detail);running=append("Выполняется · "+current);break;
            case "tool_ok": case "tool_error":
                String status=kind.equals("tool_ok")?"Готово":"Ошибка";
                String row=status+" · "+toolLabel(detail);
                if(running>=0&&running<rows.size())rows.set(running,row);else append(row);
                running=-1;current="Обработка результата";break;
            case "tool_skipped":
                current="Повторный запрос пропущен";append(current+" · "+toolLabel(detail));break;
            case "tool_restored":
                current="Результат восстановлен из кеша";append(current+" · "+toolLabel(detail));break;
            case "tool_limited":
                current="Инструмент пропущен из-за лимита";append(current+" · "+toolLabel(detail));break;
            case "budget_expanded":
                current="Продолжаю сложную задачу";append(current);break;
            case "budget":
                limited=true;current="Итог без инструментов";append("Достигнут лимит работы: "+budgetLabel(detail));break;
            case "partial":partial=true;current="Неполный результат";break;
            case "prepared":prepared=true;current="Изменения подготовлены";break;
            case "saving":current="Сохранение ответа";break;
            default:break;
        }
    }
    void finish(boolean success){
        if(finished)return;
        if(running>=0&&running<rows.size())rows.set(running,rows.get(running).replace("Выполняется · ","Прервано · "));
        running=-1;finished=true;failed=!success;current=!success?"Работа прервана":limited?"Результат ограничен лимитом":partial?"Неполный результат":prepared?"Изменения подготовлены":"Ответ получен";
    }
    private int append(String row){
        if(rows.size()>=MAX_ROWS){rows.remove(0);omittedRows++;if(running>=0)running--;}
        rows.add(row);return rows.size()-1;
    }
    int omittedRows(){return omittedRows;}
    List<String> recentRows(int limit){
        int from=Math.max(0,rows.size()-Math.max(0,limit));
        return Collections.unmodifiableList(rows.subList(from,rows.size()));
    }
    /** The header already shows the active trailing row; keep it in the durable trace, not twice on screen. */
    List<String> historyRows(){
        int end=rows.size();
        if(!finished&&end>0){
            String tail=rows.get(end-1);
            if(tail.equals(current)||tail.equals("Выполняется · "+current))end--;
        }
        return Collections.unmodifiableList(rows.subList(0,end));
    }
    String current(){return current;}
    int calls(){return calls;}
    boolean finished(){return finished;}
    boolean failed(){return failed;}
    boolean limited(){return limited;}
    List<String> rows(){return Collections.unmodifiableList(rows);}
    private static String budgetLabel(String reason){
        switch(reason){
            case "rounds":return "шаги модели";
            case "calls":return "вызовы инструментов";
            case "output":return "объём результатов";
            case "stalled":return "нет новых результатов";
            default:return "лимит ресурсов";
        }
    }
    static String toolLabel(String detail){
        String[] parts=detail.split("\\|",3);
        String name=parts[0],operation=parts.length>1?parts[1]:"",target=parts.length>2?parts[2]:"";
        // Only native allowlisted metadata; do not show unknown payloads.
        String action=actionLabel(name,operation);
        if(!target.isEmpty()&&!action.equals("Неизвестный инструмент")&&target.length()<=110
                &&target.matches("[a-zA-Z0-9._/ #()+-]+"))return action+" · "+target;
        return action;
    }
    private static String actionLabel(String name,String operation){
        switch(name){
            case "github_list_repositories":case "github_search":return "Поиск репозиториев GitHub";
            case "github_list_branches":return "Чтение веток GitHub";
            case "github_account_read":case "github_read":
                switch(operation){
                    case "file":return "Чтение файла GitHub";
                    case "directory":return "Просмотр папки GitHub";
                    case "commits":return "Чтение коммитов GitHub";
                    case "issues":return "Чтение задач GitHub";
                    case "pulls":return "Чтение pull requests";
                    default:return "Изучение репозитория GitHub";
                }
            case "github_read_file_range":return "Чтение файла GitHub";
            case "github_find_files":return "Поиск файлов GitHub";
            case "github_search_file":return "Поиск текста в файле";
            case "github_inspect":return "Изучение изменений и обсуждений";
            case "github_actions":
                switch(operation){
                    case "logs":return "Чтение журнала CI";
                    case "annotations":return "Чтение ошибок CI";
                    case "jobs":case "job":return "Проверка заданий CI";
                    case "runs":case "run":return "Проверка запусков CI";
                    default:return "Проверка GitHub Actions";
                }
            case "git_cli":
                switch(operation){
                    case "file":return "Чтение файла GitHub";
                    case "directory":return "Просмотр дерева Git";
                    case "refs":return "Проверка ветки Git";
                    default:return "Чтение истории Git";
                }
            case "gh_cli":return "Запрос к GitHub";
            case "github_propose_commit":return "Подготовка файлов (без push)";
            case "github_propose_patch":return "Редактирование файлов (без push)";
            case "github_staged":return "Проверка подготовленных файлов";
            case "github_finalize_changes":return "Завершение плана изменений";
            case "web_search":return "Поиск в интернете";
            case "web_open":return "Чтение веб-страницы";
            case "hive_delegate":return "Делегирование агентам Улья";
            case "review_reconcile":return "Сопоставление замечаний ревью";
            case "utility_base64_encode":return "Кодирование Base64";
            case "utility_base64_decode":return "Декодирование Base64";
            case "utility_hash_sha256":return "Вычисление SHA-256";
            case "utility_hash_sha512":return "Вычисление SHA-512";
            case "utility_json_format":return "Форматирование JSON";
            case "utility_json_minify":return "Сжатие JSON";
            case "utility_uuid_v4":return "Создание UUID";
            case "utility_text_case_convert":return "Преобразование регистра текста";
            default:return "Неизвестный инструмент";
        }
    }
}
