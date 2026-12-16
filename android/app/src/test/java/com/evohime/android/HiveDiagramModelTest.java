package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class HiveDiagramModelTest {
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
