package com.evohime.android;

/** Screen-relative bounds in dp for the shared dialog and popup surfaces. */
final class EvaSurfaceSize {
    private EvaSurfaceSize(){}
    static int dialogWidth(int screen){return Math.max(1,Math.min(460,screen-32));}
    static int pickerHeight(int screen){return Math.max(1,Math.min(560,screen-40));}
    static int menuWidth(int screen){return Math.max(1,Math.min(280,screen-24));}
}
