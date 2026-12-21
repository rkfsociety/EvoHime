package com.evohime.android;

/** Values supported by the shared Rust ReasoningEffort contract. */
enum ChatEffort {
    AUTO("auto","Авто"),
    OFF("off","Без размышлений"),
    LOW("low","Низкий"),
    MEDIUM("medium","Средний"),
    HIGH("high","Высокий"),
    MAX("max","Максимальный");
    final String id,label;
    ChatEffort(String id,String label){this.id=id;this.label=label;}
    static ChatEffort fromId(String id){
        for(ChatEffort effort:values())if(effort.id.equals(id))return effort;
        return AUTO;
    }
}
