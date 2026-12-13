package com.evohime.android;
import android.content.Context;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.security.KeyStore;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
final class ProviderSecret {
    private static String alias(RouterProvider provider){return "evohime."+provider.id;}
    private static String slot(RouterProvider provider){return provider==RouterProvider.LITEROUTER?"key":"key_"+provider.id;}
    private static SecretKey key(RouterProvider provider) throws Exception {
        String ALIAS=alias(provider);
        KeyStore ks=KeyStore.getInstance("AndroidKeyStore");ks.load(null);
        if(!ks.containsAlias(ALIAS)){KeyGenerator gen=KeyGenerator.getInstance("AES","AndroidKeyStore");gen.init(new KeyGenParameterSpec.Builder(ALIAS,KeyProperties.PURPOSE_ENCRYPT|KeyProperties.PURPOSE_DECRYPT).setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build());gen.generateKey();}
        return (SecretKey)ks.getKey(ALIAS,null);
    }
    static synchronized void save(Context c,RouterProvider provider,String value) throws Exception {
        Cipher cipher=Cipher.getInstance("AES/GCM/NoPadding");cipher.init(Cipher.ENCRYPT_MODE,key(provider));
        String encoded=Base64.encodeToString(cipher.getIV(),Base64.NO_WRAP)+":"+Base64.encodeToString(cipher.doFinal(value.getBytes(java.nio.charset.StandardCharsets.UTF_8)),Base64.NO_WRAP);
        if(!c.getSharedPreferences("provider_secret",0).edit().putString(slot(provider),encoded).commit())throw new java.io.IOException("Save failed");
    }
    static synchronized String load(Context c,RouterProvider provider) throws Exception {
        String value=c.getSharedPreferences("provider_secret",0).getString(slot(provider),"");
        if(value.isEmpty())return "";
        String[] parts=value.split(":",2);Cipher cipher=Cipher.getInstance("AES/GCM/NoPadding");cipher.init(Cipher.DECRYPT_MODE,key(provider),new GCMParameterSpec(128,Base64.decode(parts[0],Base64.NO_WRAP)));
        return new String(cipher.doFinal(Base64.decode(parts[1],Base64.NO_WRAP)),java.nio.charset.StandardCharsets.UTF_8);
    }
    static synchronized boolean isSaved(Context c,RouterProvider provider) {
        String value=c.getSharedPreferences("provider_secret",0).getString(slot(provider),"");
        return value!=null && !value.isEmpty();
    }
}
