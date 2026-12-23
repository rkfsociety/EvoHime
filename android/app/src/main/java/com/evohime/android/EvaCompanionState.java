package com.evohime.android;

/** Presentation-only state projection. No model requests or independent agent. */
enum EvaCompanionState {
    IDLE, THINKING, WORKING, HIVE, SPEAKING, WAITING, SUCCESS, ERROR, OFFLINE;
    static EvaCompanionState progress(EvaCompanionState current,String kind,String detail){
        if(kind==null)return current;
        switch(kind){
            case "accepted":case "model":case "tool_ok":case "reads_restored":case "attempt_resumed":return THINKING;
            case "tool_start":return detail!=null&&detail.split("\\|",2)[0].equals("hive_delegate")?HIVE:WORKING;
            case "reasoning":return THINKING;
            case "saving":return SPEAKING;
            case "pacing":return WAITING; // historical possible pacing; do not claim a provider quota specifically
            case "prepared":return WAITING;
            case "tool_error":return WORKING; // tool-level failure can recover; task outcome decides ERROR
            default:return current;
        }
    }
    boolean announces(){return this!=IDLE;}
    boolean importantSpeech(){return this==WAITING||this==SUCCESS||this==ERROR||this==OFFLINE;}
    String label(boolean en){
        switch(this){
            case THINKING:return en?"Thinking":"Обдумываю задачу";
            case WORKING:return en?"Using tools":"Использую инструменты";
            case HIVE:return en?"Coordinating Hive":"Координирую Улей";
            case SPEAKING:return en?"Preparing reply":"Формирую ответ";
            case WAITING:return en?"Waiting":"Ожидаю";
            case SUCCESS:return en?"Task completed":"Задача выполнена";
            case ERROR:return en?"Task error":"Произошла ошибка";
            case OFFLINE:return en?"Core unavailable":"Core недоступен";
            default:return en?"Eva is here":"Ева рядом";
        }
    }
}
