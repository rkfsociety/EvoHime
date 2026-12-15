package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class EvaSurfaceSizeTest {
    @Test public void compactScreensRetainOuterMargins(){
        assertEquals(288,EvaSurfaceSize.dialogWidth(320));
        assertEquals(296,EvaSurfaceSize.pickerHeight(336));
        assertEquals(216,EvaSurfaceSize.menuWidth(240));
    }
    @Test public void largeScreensCapSurfaceSize(){
        assertEquals(460,EvaSurfaceSize.dialogWidth(800));
        assertEquals(560,EvaSurfaceSize.pickerHeight(1000));
        assertEquals(280,EvaSurfaceSize.menuWidth(800));
    }
    @Test public void tinyOrUnknownWindowDimensionsRemainPositive(){
        assertEquals(1,EvaSurfaceSize.dialogWidth(0));
        assertEquals(1,EvaSurfaceSize.pickerHeight(20));
        assertEquals(1,EvaSurfaceSize.menuWidth(0));
    }
}
