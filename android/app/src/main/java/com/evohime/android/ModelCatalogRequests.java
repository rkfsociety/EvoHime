package com.evohime.android;

/** UI-thread request coordination: a replaced credential invalidates older replies. */
final class ModelCatalogRequests {
    private int generation;
    private boolean busy, pending;
    boolean busy(){return busy;}
    int begin(){if(busy)throw new IllegalStateException("Request already running");busy=true;return generation;}
    void keyChanged(){generation++;if(busy)pending=true;}
    // A changed active credential invalidates old results but never starts
    // a new provider request merely because the owner edited keys.
    void credentialChanged(){generation++;pending=false;}
    boolean isCurrent(int request){return request==generation;}
    boolean finish(){busy=false;boolean reload=pending;pending=false;return reload;}
}
