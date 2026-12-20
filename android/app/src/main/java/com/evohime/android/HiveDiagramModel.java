package com.evohime.android;

/** Presentation limits only; the native Hive snapshot remains authoritative. */
final class HiveDiagramModel {
    private static final int[] COLORS={0xff91d8ee,0xffb7aaff,0xff80dfb4,0xffffba85,0xffe6a9d8,0xffb5c8ff};
    final int[] colors;
    int known, busy;
    private final String cityId;

    HiveDiagramModel(String cityId,int count){
        this.cityId=cityId;
        colors=new int[markers(count)];
        java.util.Arrays.fill(colors,0xff8496ab);
    }

    void add(String id,int color,boolean working){
        if(cityId.isEmpty()||!cityId.equals(id))return;
        // Keep working agents visible even when the ring is full.
        int index=working?busy:known;
        if(index<colors.length){
            if(working)System.arraycopy(colors,index,colors,index+1,colors.length-index-1);
            colors[index]=color;
        }
        known++;
        if(working)busy++;
    }

    String caption(int total){
        String status=known==0&&total>0?"Нет данных о занятости · Агентов "+total:
            known==total?"Заняты "+busy+" из "+total:"Заняты не менее "+busy+" из "+total;
        return status+(total>colors.length?" · На схеме "+colors.length:"");
    }
    static int markers(int count){return Math.max(0,Math.min(12,count));}
    static int agentColor(String city,String sector,String name){
        return COLORS[Math.floorMod((city+"|"+sector+"|"+name).hashCode(),COLORS.length)];
    }
}
