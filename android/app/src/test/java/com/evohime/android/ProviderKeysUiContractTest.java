package com.evohime.android;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import org.junit.Test;
import static org.junit.Assert.*;

/** Source-level rail contract; real device/Keystore behavior still needs Android acceptance. */
public class ProviderKeysUiContractTest {
    private static String source(String file)throws Exception{
        for(String root:new String[]{"src/main","app/src/main","android/app/src/main"}){
            Path path=Paths.get(root,"java","com","evohime","android",file);
            if(Files.isRegularFile(path))return new String(Files.readAllBytes(path),StandardCharsets.UTF_8);
        }
        throw new AssertionError("Source file unavailable: "+file);
    }
    @Test public void allVendorsUseOneExplicitNamedEditorWithoutSpinnerActivation()throws Exception{
        String code=source("MainActivity.java");
        assertTrue(code.contains("buildProviderKeyManagement(panel)"));
        assertFalse(code.contains("ProviderSecret.save("));
        assertFalse(code.contains("LiteRouterKeys.add("));
        assertFalse(code.contains("LiteRouterKeys.remove("));
        int start=code.indexOf("private void buildProviderKeyManagement("),end=code.indexOf("private void showProviderKeyEditor(",start);
        assertTrue(start>=0&&end>start);
        String editor=code.substring(start,end);
        assertTrue(editor.contains("activate.setOnClickListener"));
        assertTrue(editor.contains("editProviderCredential(state.provider,true"));
        assertFalse(editor.contains("keys.setOnItemSelectedListener"));
        assertTrue(editor.contains("ProviderKeys.remove"));
        for(RouterProvider route:RouterProvider.values())assertTrue(ProviderKeyStatus.usesNamedKeys(route));
    }
    @Test public void credentialMutationDoesNotStartProviderRequestsAndLoadDoesNotRotateKeystore()throws Exception{
        String code=source("MainActivity.java");
        int start=code.indexOf("private void providerCredentialChanged("),end=code.indexOf("private void buildProviderKeyManagement(",start);
        assertTrue(start>=0&&end>start);
        String changed=code.substring(start,end);
        assertTrue(changed.contains("invalidateChatCatalog(false)"));
        assertFalse(changed.contains("loadModelCatalog()"));
        assertFalse(changed.contains("refreshProviderAccount()"));
        assertFalse(changed.contains("liteRouterFetch.run()"));
        String secret=source("ProviderSecret.java");
        assertTrue(secret.contains("Cipher.DECRYPT_MODE,key(provider,false)"));
        assertTrue(secret.contains("GITHUB_ALIAS=\"evohime.github.account\",GITHUB_SLOT=\"github_account_v1\""));
        String github=source("GithubAccount.java");
        assertTrue(github.contains("ProviderSecret.loadGithubAccount(context)"));
        assertTrue(github.contains("ProviderSecret.saveGithubAccount(context,"));
        assertTrue(github.contains("ProviderSecret.removeGithubAccount(context)"));
        assertFalse(secret.contains("loadValue(Context"));
    }
}
