package com.evohime.android;

/** Display and bound model-generated catalog labels without changing chat IDs. */
final class ChatTitle {
    private ChatTitle(){}
    static String display(String name){return name.isEmpty()?"Новый чат":name;}
    static String clean(String generated){
        if(generated==null)return "";
        String value=generated.trim().split("\\R",2)[0].trim();
        value=value.replaceAll("^[\\s\"'«»“”‘’*#]+|[\\s\"'«»“”‘’*]+$","").trim();
        value=value.replaceAll("[\\p{Cntrl}\\p{Cf}]","").trim();
        if(value.length()>80){int end=80;if(Character.isHighSurrogate(value.charAt(end-1)))end--;value=value.substring(0,end).trim();}
        return value;
    }
}
