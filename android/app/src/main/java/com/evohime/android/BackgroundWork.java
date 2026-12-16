package com.evohime.android;

/** Main-thread-owned count of actual workers, not pending drafts or approval screens. */
final class BackgroundWork {
    private int active;
    boolean hasWork(){return active>0;}
    int count(){return active;}
    Lease begin(){active++;return new Lease();}
    final class Lease implements AutoCloseable {
        private boolean closed;
        @Override public void close(){
            if(!closed){closed=true;active--;}
        }
    }
}
