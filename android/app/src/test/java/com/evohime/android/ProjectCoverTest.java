package com.evohime.android;

import org.junit.Test;
import static org.junit.Assert.*;

public class ProjectCoverTest {
    @Test public void repositoryWinsAndOwnerDoesNotInfluenceSelection(){
        assertEquals(ProjectCover.HIVE,ProjectCover.resolve("1","Игра","rkfsociety/EvoHime",""));
        assertEquals(ProjectCover.MOBILE,ProjectCover.resolve("2","Ева","server/eva-android-test",""));
        assertEquals(ProjectCover.SERVER,ProjectCover.resolve("3","Цех","org/server-workshop-panel",""));
        assertEquals(ProjectCover.CAMERA,ProjectCover.resolve("4","IDMVS","ai/Hik3200-USB",""));
    }
    @Test public void russianAndEnglishNamesAndManualSelection(){
        assertEquals(ProjectCover.GAME,ProjectCover.resolve("1","БДО","",""));
        assertEquals(ProjectCover.GAME,ProjectCover.resolve("1","Black Desert Online","",""));
        assertEquals(ProjectCover.DATA,ProjectCover.resolve("1","Отчёты","",""));
        assertEquals(ProjectCover.LAKE,ProjectCover.resolve("1","Личные","",""));
        assertEquals(ProjectCover.BOOKS,ProjectCover.resolve("1","BDO","org/android","BOOKS"));
        assertEquals(ProjectCover.GEARS,ProjectCover.resolve("1","Шестерня","","retired"));
        assertEquals(ProjectCover.resolve("id","АБВ","",""),ProjectCover.resolve("id","XYZ","",""));
    }
}
