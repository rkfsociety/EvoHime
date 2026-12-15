package com.evohime.android;

/** Plain, bounded presentation of the published Android release notes. */
final class UpdatePresentation {
    private UpdatePresentation(){}
    static String size(long bytes){
        return String.format(java.util.Locale.forLanguageTag("ru-RU"),"Размер обновления: %.1f МБ",bytes/1048576.0);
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
