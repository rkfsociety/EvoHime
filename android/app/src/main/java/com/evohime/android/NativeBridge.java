package com.evohime.android;
final class NativeBridge {
    static { System.loadLibrary("evohime_android"); }
    static native String probe(String root);
    static native String stop();
    private NativeBridge() {}
}
