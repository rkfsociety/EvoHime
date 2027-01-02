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
    static boolean bannerVisible(boolean compatibleUpdateAvailable){return compatibleUpdateAvailable;}
    static boolean bannerVisibleOnPage(boolean compatibleUpdateAvailable,int page){
        if(!compatibleUpdateAvailable)return false;
        for(int mainPage:MobileNavigation.order())if(mainPage==page)return true;
        return false;
    }
    static String bannerTitle(boolean english){return english?"Update available":"Доступно обновление";}
    static String bannerStatus(String message,boolean english){
        if(message.startsWith("Загрузка APK")){
            int percent=downloadPercent(message);
            return english?"Downloading · "+percent+"%":"Загрузка · "+percent+"%";
        }
        if(message.startsWith("Не удалось загрузить или проверить APK"))
            return english?"Failed to download or verify APK. Tap to retry":message;
        if(message.startsWith("Не удалось подготовить APK к установке"))
            return english?"Failed to prepare APK for installation":message;
        if(message.startsWith("Не удалось начать установку"))
            return english?"Failed to start installation. Tap to retry":"Не удалось начать установку. Нажмите для повтора";
        if(message.startsWith("Не удалось проверить обновления"))
            return english?"Update check failed. Tap to retry":message;
        if(message.startsWith("Не удалось открыть разрешения Android"))
            return english?"Could not open Android install permission":message;
        if(message.startsWith("Разрешите установку из EvoHime"))
            return english?"Allow installs from EvoHime in Android settings":message;
        if(message.startsWith("Завершите текущую работу перед установкой"))
            return english?"Finish current work before installation":message;
        if(message.startsWith("Обновление готово"))
            return english?"APK verified · tap to install":"APK проверен · нажмите для установки";
        if(message.startsWith("Подготовка установки")||message.startsWith("Подтвердите установку"))
            return english?"APK verified · Android will ask to install":"APK проверен · подтвердите установку Android";
        if(message.startsWith("Установка прервана")||message.startsWith("Установка из Евы не разрешена"))
            return english?"Installation needs attention. Tap to retry":"Нужно продолжить установку. Нажмите для повтора";
        return "";
    }
    static String bannerAccessibilityLabel(String status,boolean english){
        return bannerTitle(english)+(status.isEmpty()?"":", "+status);
    }
    static boolean shouldInstallVerified(AndroidUpdate available,boolean verifiedFile,AndroidUpdate verified){
        return verifiedFile&&available!=null&&verified!=null&&available.version.equals(verified.version)
            &&available.size==verified.size&&available.digest.equals(verified.digest);
    }
    static int downloadPercent(String message){
        int marker=message.lastIndexOf(' ');
        if(marker<0)return 0;
        try{return Math.max(0,Math.min(100,Integer.parseInt(message.substring(marker+1).replace("%",""))));}
        catch(NumberFormatException ignored){return 0;}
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
