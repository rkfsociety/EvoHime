package com.evohime.android;

import java.io.IOException;

/** Immutable metadata for one published APK; no server-controlled download URL is trusted. */
final class AndroidUpdate {
    final String version,digest;
    final long size,assetId,manifestAssetId;
    AndroidUpdate(String version,long size,String digest) throws IOException {
        this(version,size,digest,0);
    }
    AndroidUpdate(String version,long size,String digest,long assetId) throws IOException {
        this(version,size,digest,assetId,0);
    }
    AndroidUpdate(String version,long size,String digest,long assetId,long manifestAssetId) throws IOException {
        try{versionNumber(version);}catch(IllegalArgumentException e){throw new IOException("Некорректная версия обновления",e);}
        if(size<=0||size>536870912L||assetId<0||manifestAssetId<0||digest==null||!digest.matches("sha256:[0-9a-fA-F]{64}"))
            throw new IOException("Некорректные метаданные обновления");
        this.version=version;this.size=size;this.digest=digest;this.assetId=assetId;this.manifestAssetId=manifestAssetId;
    }
    String assetApiUrl(){return "https://api.github.com/repos/rkfsociety/EvoHime/releases/assets/"+assetId;}
    boolean isNewerThan(String installed){return versionNumber(version)>versionNumber(installed);}
    static String freshUrl(String address,long nonce){return address+(address.contains("?")?"&":"?")+"evohime_refresh="+Long.toUnsignedString(nonce);}
    private static long versionNumber(String s){
        if(s==null||!s.matches("[0-9]+\\.[0-9]+\\.[0-9]+"))throw new IllegalArgumentException("version");
        String[] parts=s.split("\\.");
        long a=Long.parseLong(parts[0]),b=Long.parseLong(parts[1]),c=Long.parseLong(parts[2]);
        if(a>999999||b>999||c>999)throw new IllegalArgumentException("version");
        return a*1000000+b*1000+c;
    }
}
