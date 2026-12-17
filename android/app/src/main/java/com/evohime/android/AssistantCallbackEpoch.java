package com.evohime.android;

/** Main-thread lifecycle token. Old platform callbacks cannot target a new capture. */
final class AssistantCallbackEpoch {
    private long epoch;
    long next(){return ++epoch;}
    boolean current(long token){return token==epoch;}
    void invalidate(){++epoch;}
}
