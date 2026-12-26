package com.evohime.android;

/** Layout and credential-status labels; never accepts or exposes secret values. */
final class SettingsPresentation {
    private SettingsPresentation(){}
    static String chatCount(int count){
        int last=count%10, pair=count%100;
        return count+" "+(pair>=11&&pair<=14?"чатов":last==1?"чат":last>=2&&last<=4?"чата":"чатов");
    }
    static String cityCount(int count){
        int last=count%10, lastTwo=count%100;
        return count+" "+(lastTwo>=11&&lastTwo<=14?"городов":last==1?"город":last>=2&&last<=4?"города":"городов");
    }
    /** Display-only normalization of old automatic Hive agent labels. */
    static String hiveAgentName(String name,boolean english){
        String alias=name.trim().replaceAll("\\s+"," ").toLowerCase(java.util.Locale.ROOT);
        switch(alias){
            case "архитектор города":case "архитектор системы":
            case "city architect":case "system architect":
                return english?"System architect":"Архитектор системы";
            default:return name;
        }
    }
    static String hiveSystemFallback(boolean primary,boolean english){
        return english?(primary?"Main system":"System"):(primary?"Главная система":"Система");
    }
    static String moduleTitle(String id){
        switch(id){
            case "media-voice":return "Голос и медиа";
            case "model-adapters":return "Адаптеры моделей";
            case "model-router":return "Маршрутизация моделей";
            case "rag-memory":return "Поиск по памяти";
            case "research":return "Исследования";
            case "tools-workspace":return "Рабочие инструменты";
            case "workflow-engine":return "Рабочие процессы";
            case "evals":return "Оценка и ревью";
            default:return id;
        }
    }
    static String foregroundHiveLabel(){return "Ева обрабатывает запрос проекта";}
    static boolean showEmptyProject(int active,int archived){return active==0&&archived==0;}
    static int moduleIcon(String id){
        switch(id){
            case "Ядро":return 8;
            case "SQLite":case "Память":return 7;
            case "Шлюз моделей":case "model-router":return 14;
            case "media-voice":return 11;
            case "model-adapters":return 3;
            case "rag-memory":case "research":return 13;
            case "tools-workspace":return 15;
            case "workflow-engine":return 16;
            case "Улей":return 1;
            default:return 3;
        }
    }
    static String coreUserIssue(int state){
        return state==1?"":"Ева временно недоступна";
    }
    static String emptyAgentsHint(boolean teamAvailable){
        return teamAvailable?"Начните сообщение с /team, чтобы подключить специалистов.":"Команда временно недоступна.";
    }
    static int moduleColumns(int screenWidthDp,float fontScale){
        return screenWidthDp>=360&&fontScale<=1.15f?2:1;
    }
    static String providerSummary(String providerId,boolean keySaved){
        String name;
        switch(providerId){
            case "literouter": name="LiteRouter";break;
            case "unorouter": name="UnoRouter";break;
            case "deepseek": name="DeepSeek";break;
            case "routmy": case "rout.my": name="rout.my";break;
            default:name=providerId;
        }
        return name+" · "+(keySaved?"ключ сохранён":"нужен ключ");
    }
}
