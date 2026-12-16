package com.evohime.android;

/** Presentation limits only; the native Hive snapshot remains authoritative. */
final class HiveDiagramModel {
    private static final int[] COLORS={0xff91d8ee,0xffb7aaff,0xff80dfb4,0xffffba85,0xffe6a9d8,0xffb5c8ff};
    private HiveDiagramModel(){}
    static int markers(int count){return Math.max(0,Math.min(12,count));}
    static int agentColor(String city,String sector,String name){
        return COLORS[Math.floorMod((city+"|"+sector+"|"+name).hashCode(),COLORS.length)];
    }
}
