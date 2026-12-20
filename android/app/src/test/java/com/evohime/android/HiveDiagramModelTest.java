package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class HiveDiagramModelTest {
    @Test public void busyAgentsDisplaceIdleMarkersOnlyInTheirOwnCity(){
        HiveDiagramModel model=new HiveDiagramModel("a",14);
        model.add("b",99,true);
        assertEquals("Нет данных о занятости · Агентов 14 · На схеме 12",model.caption(14));
        for(int i=0;i<12;i++)model.add("a",i,false);
        model.add("a",42,true);
        assertEquals("Заняты не менее 1 из 14 · На схеме 12",model.caption(14));
        model.add("a",43,true);
        assertEquals("Заняты 2 из 14 · На схеме 12",model.caption(14));
        assertArrayEquals(new int[]{42,43,0,1,2,3,4,5,6,7,8,9},model.colors);
    }
    @Test public void diagramDoesNotInventMarkersAndBoundsDenseCities(){
        assertEquals(0,HiveDiagramModel.markers(0));
        assertEquals(0,HiveDiagramModel.markers(-1));
        assertEquals(3,HiveDiagramModel.markers(3));
        assertEquals(12,HiveDiagramModel.markers(Integer.MAX_VALUE));
    }
    @Test public void agentColorIsStableAndOpaque(){
        int color=HiveDiagramModel.agentColor("Hive","Research","Agent");
        assertEquals(color,HiveDiagramModel.agentColor("Hive","Research","Agent"));
        assertEquals(0xff,color>>>24);
    }
}
