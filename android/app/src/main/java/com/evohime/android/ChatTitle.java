package com.evohime.android;

/** Display and bound model-generated catalog labels without changing chat IDs. */
final class ChatTitle {
    private ChatTitle(){}
    static String display(String name){return name.isEmpty()?"Новый чат":name;}
    /** A local label from an actual submitted prompt, never a recovery command. */
    static String fromSubmittedPrompt(String prompt){
        if(prompt==null||prompt.trim().isEmpty()||"/continue".equals(prompt.trim()))return "";
        return shortExcerpt(prompt);
    }
    static String shortExcerpt(String prompt){
        String text=clean(prompt);
        String[] words=text.split("\\s+");
        StringBuilder out=new StringBuilder();
        for(String word:words){if(out.length()>0)out.append(' ');out.append(word);if(out.toString().split("\\s+").length>=6)break;}
        String value=out.toString();
        if(value.length()>48){int end=48;if(Character.isHighSurrogate(value.charAt(end-1)))end--;value=value.substring(0,end).trim();}
        return value;
    }
    static String clean(String generated){
        if(generated==null)return "";
        String value=generated.trim().split("\\R",2)[0].trim();
        value=value.replaceAll("^[\\s\"'«»“”‘’*#]+|[\\s\"'«»“”‘’*]+$","").trim();
        value=value.replaceAll("[\\p{Cntrl}\\p{Cf}]","").trim();
        if(value.length()>80){int end=80;if(Character.isHighSurrogate(value.charAt(end-1)))end--;value=value.substring(0,end).trim();}
        return value;
    }
}
