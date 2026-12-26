package com.evohime.android;

import java.util.Map;
import org.junit.Test;
import static org.junit.Assert.*;

public class HiveDiagramModelTest {
    private HiveDiagramModel city(boolean paused,int modules,int dispatches){
        return new HiveDiagramModel("project","city-logical-project","Проект",true,true,paused,1,modules,2,dispatches,false);
    }

    @Test public void actualCoordinatesAndStableAgentIdsSurviveBusyStateChanges(){
        HiveDiagramModel first=city(false,1,0),second=city(false,1,0);
        for(HiveDiagramModel model:new HiveDiagramModel[]{first,second}){
            model.addSector("sector","Разработка","executor",1,0);
            model.addModule("module","Клиент","Интерфейс",190,0,2,14);
        }
        first.addAgent("agent-b","Агент Б","executor","sector",false);
        first.addAgent("agent-a","Агент А","executor","sector",true);
        second.addAgent("agent-a","Агент А","executor","sector",false);
        second.addAgent("agent-b","Агент Б","executor","sector",true);
        Map<String,HiveDiagramModel.Marker> a=first.markers(),b=second.markers();
        assertEquals(5,a.size());
        for(String id:new String[]{"agent-a","agent-b"}){
            assertEquals(a.get(id).x,b.get(id).x,0.0001f);
            assertEquals(a.get(id).y,b.get(id).y,0.0001f);
            assertEquals(a.get(id).color,b.get(id).color);
        }
        assertTrue(a.get("agent-a").busy);assertFalse(b.get("agent-a").busy);
        assertEquals(3f,a.get("module").y,0.001f);
        assertEquals(14,a.get("module").files);
        assertEquals(190,a.get("module").hue);
        assertEquals(1,first.visibleSectors());assertEquals(1,first.visibleModules());
    }

    @Test public void onlyKnownRealEndpointsAreDrawnAndPausedMapHasNoPulses(){
        HiveDiagramModel model=city(false,1,1);
        model.addSector("sector","Работа","executor",1,0);
        model.addModule("module","Модуль","Район",20,2,0,7);
        model.addAgent("agent","Имя","executor","sector",true);
        model.addAgent("wrong","Неизвестный","executor","foreign",true);
        model.addEdge("module","unknown",true);
        assertTrue(model.edges().isEmpty());
        model.addDispatch("sector","module","agent","file_access","read");
        model.addDispatch("sector","missing","agent","file_access","read");
        model.addDispatch("sector","module","agent","invented","read");
        assertEquals(1,model.dispatches().size());
        HiveDiagramModel.Link link=model.dispatches().get(0);
        assertEquals("agent",model.endpoint(model.markers(),link,true).id);
        assertEquals("module",model.endpoint(model.markers(),link,false).id);
        assertEquals(1,model.visibleAgents());
        HiveDiagramModel paused=city(true,0,0);
        paused.addSector("sector","Работа","executor",1,0);
        paused.addDispatch("city-logical-project:citadel","sector","agent","task","");
        assertTrue(paused.dispatches().isEmpty());
        assertFalse(paused.markers().get("city-logical-project:citadel").busy);
    }

    @Test public void missingModuleMapAndPartialSnapshotAreExplicitNotInvented(){
        HiveDiagramModel model=city(false,0,0);
        assertEquals(1,model.markers().size()); // The actual Queen only.
        assertTrue(model.caption(false).contains("Карта модулей недоступна"));
        assertTrue(model.caption(false).contains("Показано агентов 0"));
        assertTrue(model.caption(true).contains("Module map unavailable"));
        assertTrue(model.caption(true).contains("Partial view"));
        HiveDiagramModel.Bounds bounds=HiveDiagramModel.bounds(model.markers());
        assertTrue(bounds.width()>0);assertTrue(bounds.height()>0);
        model.addSector("invalid","Некорректный","executor",Integer.MAX_VALUE,0);
        assertFalse(model.markers().containsKey("invalid"));
    }

    @Test public void projectStatusUsesOnlyActualSelectedMapAndDoesNotInventGoalProgress(){
        HiveDiagramModel active=city(false,0,0);
        active.addSector("sector","Разведка","researcher",1,0);
        active.addAgent("a","Агент А","researcher","sector",true);
        assertEquals("Королева работает · Занятых среди показанных агентов: 1",active.statusLine(false));
        assertEquals("Queen working · Busy among visible agents: 1",active.statusLine(true));
        active.addAgent("b","Агент Б","reviewer","sector",false);
        assertEquals("Королева работает · Занятых агентов: 1",active.statusLine(false));
        assertTrue(active.caption(true).startsWith("Queen working · Busy agents: 1"));

        HiveDiagramModel idle=new HiveDiagramModel("other","city-logical-other","Other",true,false,false,0,0,0,0,false);
        assertEquals("Queen waiting · Busy agents: 0",idle.statusLine(true));
        HiveDiagramModel absent=new HiveDiagramModel("unknown","city-logical-unknown","Unknown",false,true,false,0,0,0,0,false);
        assertEquals("Королева недоступна · Занятых агентов: 0",absent.statusLine(false));
        assertEquals("Улей на паузе · Занятых среди показанных агентов: 0",city(true,0,0).statusLine(false));
        assertFalse(active.caption(true).contains("%"));
        assertFalse(active.caption(true).contains("Checklist"));
    }

    @Test public void russianPageKeepsMapRussianRegardlessOfDeviceLocale(){
        assertFalse(HiveDiagramModel.englishPage("Улей"));
        assertTrue(HiveDiagramModel.englishPage("Hive"));
        assertTrue(city(false,0,0).caption(HiveDiagramModel.englishPage("Улей")).contains("Агентов"));
    }

    @Test public void orbitalProjectionContainsOnlyRealNodesAndSeparatesLanes(){
        HiveDiagramModel model=city(false,24,2);
        model.addSector("sector","Сектор","executor",1,0);
        model.addAgent("agent","Агент","executor","sector",true);
        for(int i=0;i<24;i++)model.addModule("m"+i,"Модуль "+i,"Район",i*10,i,2,1);
        Map<String,HiveDiagramModel.Marker> map=model.orbitalMarkers();
        assertEquals(model.markers().keySet(),map.keySet());
        assertFalse(model.compactMap());
        assertTrue(city(false,0,0).compactMap());
        for(HiveDiagramModel.Marker a:map.values())for(HiveDiagramModel.Marker b:map.values()){
            if(a.id.equals(b.id)||a.kind==HiveDiagramModel.AGENT||b.kind==HiveDiagramModel.AGENT)continue;
            assertTrue(Math.hypot(a.x-b.x,a.y-b.y)>a.radius+b.radius);
        }
        model.addDispatch("city-logical-project","sector","agent","task","");
        model.addDispatch("agent","m0","agent","file_access","read");
        assertEquals(2,model.visibleDispatches());
        assertEquals("agent",model.endpoint(map,model.dispatches().get(1),true).id);
        assertEquals("city-logical-project:citadel",model.endpoint(map,model.dispatches().get(0),true).id);
        Map<String,HiveDiagramModel.Marker> again=model.orbitalMarkers();
        assertEquals(map.get("agent").x,again.get("agent").x,0.00001f);
        assertEquals(map.get("agent").y,again.get("agent").y,0.00001f);
    }
}
