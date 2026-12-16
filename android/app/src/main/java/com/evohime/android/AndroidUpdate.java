package com.evohime.android;

import java.io.IOException;

/** Immutable metadata for one published APK; no server-controlled download URL is trusted. */
final class AndroidUpdate {
    private static final String RELEASE="https://github.com/rkfsociety/EvoHime/releases/download/android-latest/EvoHime-Android.apk";
    private static final String ASSETS="https://api.github.com/repos/rkfsociety/EvoHime/releases/assets/";
    final String version,digest;
    final long size,assetId;
    AndroidUpdate(String version,long size,String digest,long assetId) throws IOException {
        try{versionNumber(version);}catch(IllegalArgumentException e){throw new IOException("Некорректная версия обновления",e);}
        if(size<=0||size>536870912L||digest==null||!digest.matches("sha256:[0-9a-fA-F]{64}")||assetId<0)
            throw new IOException("Некорректные метаданные обновления");
        this.version=version;this.size=size;this.digest=digest;this.assetId=assetId;
    }
    // Stored locally only after verification. Revalidation is still mandatory on restore/install.
    String cacheFileName(){return "verified-"+version+"-"+digest.substring(7).toLowerCase(java.util.Locale.ROOT)+".apk";}
    String cacheRecord(){return version+"|"+size+"|"+digest+"|"+assetId;}
    static AndroidUpdate fromCacheRecord(String record)throws IOException{
        if(record==null||record.length()>256)throw new IOException("Некорректная запись обновления");
        String[] parts=record.split("\\|",-1);
        if(parts.length!=4)throw new IOException("Некорректная запись обновления");
        try{return new AndroidUpdate(parts[0],Long.parseLong(parts[1]),parts[2],Long.parseLong(parts[3]));}
        catch(IllegalArgumentException e){throw new IOException("Некорректная запись обновления",e);}
    }
    boolean isNewerThan(String installed){return versionNumber(version)>versionNumber(installed);}
    String downloadUrl(){return RELEASE+"?version="+version+"&asset="+assetId+"&sha="+digest.substring(7);}
    String apiUrl(){if(assetId<=0)throw new IllegalStateException("Missing asset ID");return ASSETS+assetId;}
    static String freshUrl(String address,long nonce){return address+(address.contains("?")?"&":"?")+"evohime_refresh="+Long.toUnsignedString(nonce);}
    void verifyDownload(long actualSize,String actualHash) throws IOException {
        if(actualSize!=size)throw new IOException("Размер APK не совпадает с метаданными");
        if(!digest.substring(7).equalsIgnoreCase(actualHash))throw new IOException("Контрольная сумма SHA-256 не совпадает");
    }
    private static long versionNumber(String s){
        if(s==null||!s.matches("[0-9]+\\.[0-9]+\\.[0-9]+"))throw new IllegalArgumentException("version");
        String[] parts=s.split("\\.");
        long a=Long.parseLong(parts[0]),b=Long.parseLong(parts[1]),c=Long.parseLong(parts[2]);
        if(a>999999||b>999||c>999)throw new IllegalArgumentException("version");
        return a*1000000+b*1000+c;
    }
}
