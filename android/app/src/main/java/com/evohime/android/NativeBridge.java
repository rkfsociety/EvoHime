package com.evohime.android;
final class NativeBridge {
    static { System.loadLibrary("evohime_android"); }
    static native String probe(String root);
    static native String stop();
    static native boolean initialize(android.content.Context context);
    interface ChatProgress { void onProgress(String kind,String detail); }
    static native String chat(String key,String model,String prompt,String root,String turn,String chatId,String provider,String effort,boolean useMemory,boolean useTools,boolean useNetwork,String githubToken,String githubScope,boolean automaticPublish,int budgetProfile,ChatProgress progress);
    static String githubAccountRequest(String root,String action,String token,String scope,String plan){
        return githubAccountRequestWithTurn(root,action,token,scope,plan,"","");
    }
    static native String githubAccountRequestWithTurn(String root,String action,String token,String scope,String plan,String chatId,String turnId);
    static native String recordChatOutcome(String root,String chatId,String turnId,String state);
    static native String moduleRequest(String root,String action,String id,String content);
    static native String modelCatalog(String provider,String key);
    static native String history(String root,String chatId);
    static native String exportChat(String root,String chatId);
    static native String title(String key,String model,String firstMessage,String provider);
    static native String deleteChat(String root,String chatId);
    private NativeBridge() {}
}
