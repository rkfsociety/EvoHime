package com.evohime.android;

/** Plain, bounded presentation of the published Android release notes. */
final class UpdatePresentation {
    private UpdatePresentation(){}
    static boolean isCurrent(boolean available,String message){
        return !available&&"Установлена последняя версия".equals(message);
    }
    static String summary(String installed,String available,String message){
        if(available!=null)return " · "+available+" доступна";
        if(isCurrent(false,message))return " · "+installed+" ✓";
        if(message.startsWith("Не удалось"))return " · не проверено";
        return " · "+installed;
    }
    static String banner(String message,boolean ready,boolean busy,boolean installing){
        if(installing||busy||message.startsWith("Не удалось"))return message;
        return ready?"Обновление готово":"Доступно обновление";
    }
    static String size(long bytes){
        return String.format(java.util.Locale.forLanguageTag("ru-RU"),"Размер обновления: %.1f МБ",bytes/1048576.0);
    }
    static java.util.List<String> historyVersions(String history,String current){
        java.util.LinkedHashSet<String> versions=new java.util.LinkedHashSet<>();
        if(current.matches("[0-9]+\\.[0-9]+\\.[0-9]+"))versions.add(current);
        for(String line:history.split("\\r?\\n")){
            String v=line.trim();
            if(v.matches("[0-9]+\\.[0-9]+\\.[0-9]+"))versions.add(v);
            if(versions.size()>=100)break;
        }
        return new java.util.ArrayList<>(versions);
    }
    static String notes(String markdown,String version){
        boolean found=false;StringBuilder out=new StringBuilder();
        for(String line:markdown.split("\\r?\\n")){
            String value=line.trim();
            if(value.startsWith("# ")){
                if(found)break;
                found=value.equals("# "+version);continue;
            }
            if(found&&value.startsWith("- ")&&out.length()<1200){
                if(out.length()>0)out.append('\n');
                String item=value.substring(2);
                out.append("• ").append(item,0,Math.min(240,item.length()));
            }
        }
        return out.toString();
    }
}
