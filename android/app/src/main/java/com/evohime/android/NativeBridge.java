package com.evohime.android;
final class NativeBridge {
    static { System.loadLibrary("evohime_android"); }
    static native String probe(String root);
    static native String stop();
    static native String chat(String key,String model,String prompt,String root,String turn);
    static native String history(String root);
    private NativeBridge() {}
}
