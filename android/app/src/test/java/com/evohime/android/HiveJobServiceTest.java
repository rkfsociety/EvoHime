package com.evohime.android;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import org.junit.Test;
import static org.junit.Assert.*;

public class HiveJobServiceTest {
    @Test public void networkConstrainedJobsDeclareRequiredPermission() throws Exception {
        Path manifest=null;
        for(String root:new String[]{"src/main","app/src/main","android/app/src/main"}){
            Path candidate=Paths.get(root,"AndroidManifest.xml");
            if(Files.isRegularFile(candidate)){manifest=candidate;break;}
        }
        assertNotNull("AndroidManifest.xml must be available",manifest);
        String xml=new String(Files.readAllBytes(manifest),StandardCharsets.UTF_8);
        assertTrue(xml.contains("android:name=\"android.permission.ACCESS_NETWORK_STATE\""));
        assertTrue(xml.contains("android:name=\"android.permission.RECEIVE_BOOT_COMPLETED\""));
    }
    @Test public void refusedBackgroundJobCannotCrashActivity(){
        assertFalse(HiveJobService.scheduleWithGuard(()->{throw new SecurityException("platform denial");}));
        assertFalse(HiveJobService.scheduleWithGuard(()->{throw new IllegalStateException("scheduler unavailable");}));
        assertFalse(HiveJobService.scheduleWithGuard(()->false));
        assertTrue(HiveJobService.scheduleWithGuard(()->true));
    }
}
