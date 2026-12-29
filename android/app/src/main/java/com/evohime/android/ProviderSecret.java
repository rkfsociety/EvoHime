package com.evohime.android;

import android.content.Context;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.Base64;
import java.nio.charset.StandardCharsets;
import java.security.KeyStore;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;

/** Platform credential encryption. Aliases remain compatible with existing encrypted slots. */
final class ProviderSecret {
    private static final String GITHUB_ALIAS="evohime.github.account",GITHUB_SLOT="github_account_v1";
    private static String alias(RouterProvider provider){return "evohime."+provider.id;}
    private static SecretKey key(RouterProvider provider,boolean create)throws Exception{return key(alias(provider),create);}
    private static SecretKey key(String alias,boolean create)throws Exception{
        KeyStore ks=KeyStore.getInstance("AndroidKeyStore");ks.load(null);
        if(!ks.containsAlias(alias)){
            if(!create)throw new IllegalStateException("Credential keystore unavailable");
            KeyGenerator gen=KeyGenerator.getInstance("AES","AndroidKeyStore");
            gen.init(new KeyGenParameterSpec.Builder(alias,KeyProperties.PURPOSE_ENCRYPT|KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE).build());
            gen.generateKey();
        }
        java.security.Key key=ks.getKey(alias,null);
        if(!(key instanceof SecretKey))throw new IllegalStateException("Credential keystore unavailable");
        return (SecretKey)key;
    }
    // Called only while ProviderKeys holds its same-process registry lock.
    static String seal(RouterProvider provider,String value,boolean create)throws Exception{
        if(value==null||value.trim().isEmpty()||value.getBytes(StandardCharsets.UTF_8).length>8192)
            throw new IllegalArgumentException("Invalid API key");
        Cipher cipher=Cipher.getInstance("AES/GCM/NoPadding");cipher.init(Cipher.ENCRYPT_MODE,key(provider,create));
        return Base64.encodeToString(cipher.getIV(),Base64.NO_WRAP)+":"+
            Base64.encodeToString(cipher.doFinal(value.getBytes(StandardCharsets.UTF_8)),Base64.NO_WRAP);
    }
    static String unseal(RouterProvider provider,String encoded)throws Exception{
        String[] parts=encoded.split(":",2);
        if(parts.length!=2||parts[0].isEmpty()||parts[1].isEmpty())throw new IllegalStateException("Credential unavailable");
        Cipher cipher=Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE,key(provider,false),new GCMParameterSpec(128,Base64.decode(parts[0],Base64.NO_WRAP)));
        return new String(cipher.doFinal(Base64.decode(parts[1],Base64.NO_WRAP)),StandardCharsets.UTF_8);
    }
    // GitHub OAuth is not a model-provider credential family. Preserve its
    // existing encrypted account slot and alias, with no arbitrary alias API.
    static synchronized String loadGithubAccount(Context context)throws Exception{
        String encoded=context.getSharedPreferences("provider_secret",Context.MODE_PRIVATE).getString(GITHUB_SLOT,"");
        if(encoded==null||encoded.isEmpty())return "";
        String[] parts=encoded.split(":",2);
        if(parts.length!=2||parts[0].isEmpty()||parts[1].isEmpty())throw new IllegalStateException("GitHub account unavailable");
        Cipher cipher=Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.DECRYPT_MODE,key(GITHUB_ALIAS,false),new GCMParameterSpec(128,Base64.decode(parts[0],Base64.NO_WRAP)));
        return new String(cipher.doFinal(Base64.decode(parts[1],Base64.NO_WRAP)),StandardCharsets.UTF_8);
    }
    static synchronized void saveGithubAccount(Context context,String value)throws Exception{
        android.content.SharedPreferences store=context.getSharedPreferences("provider_secret",Context.MODE_PRIVATE);
        Cipher cipher=Cipher.getInstance("AES/GCM/NoPadding");
        cipher.init(Cipher.ENCRYPT_MODE,key(GITHUB_ALIAS,!store.contains(GITHUB_SLOT)));
        String encoded=Base64.encodeToString(cipher.getIV(),Base64.NO_WRAP)+":"+
            Base64.encodeToString(cipher.doFinal(value.getBytes(StandardCharsets.UTF_8)),Base64.NO_WRAP);
        if(!store.edit().putString(GITHUB_SLOT,encoded).commit())throw new java.io.IOException("Save failed");
    }
    static synchronized void removeGithubAccount(Context context)throws Exception{
        if(!context.getSharedPreferences("provider_secret",Context.MODE_PRIVATE).edit().remove(GITHUB_SLOT).commit())
            throw new java.io.IOException("Remove failed");
    }
    static boolean isSaved(Context context,RouterProvider provider){return ProviderKeys.saved(context,provider);}
}
