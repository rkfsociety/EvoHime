package com.evohime.android;

/** Values supported by the shared Rust ReasoningEffort contract. */
enum ChatEffort {
    AUTO("auto","Авто","Автоматический"),
    OFF("off","Без размышлений","Без размышлений"),
    LOW("low","Низкий","Низкий"),
    MEDIUM("medium","Средний","Средний"),
    HIGH("high","Высокий","Высокий"),
    MAX("max","Макс","Максимальный");
    final String id,label,fullLabel;
    ChatEffort(String id,String label,String fullLabel){this.id=id;this.label=label;this.fullLabel=fullLabel;}
    static ChatEffort fromId(String id){
        for(ChatEffort effort:values())if(effort.id.equals(id))return effort;
        return AUTO;
    }
}
