package com.evohime.android;

import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.Paths;
import java.util.stream.Stream;
import org.junit.Test;
import static org.junit.Assert.*;

/** Prevent app-owned windows from silently falling back to platform dialog styling. */
public class EvaDialogStyleContractTest {
    private static Path sourceRoot() {
        for (String root : new String[]{"src/main/java", "app/src/main/java", "android/app/src/main/java"}) {
            Path path = Paths.get(root);
            if (Files.isRegularFile(path.resolve("com/evohime/android/MainActivity.java"))) return path;
        }
        throw new AssertionError("Android source root not found");
    }

    private static String source(Path path) throws Exception {
        return new String(Files.readAllBytes(path), StandardCharsets.UTF_8);
    }

    @Test public void appOwnedDialogsUseSharedSurface() throws Exception {
        try (Stream<Path> paths = Files.walk(sourceRoot())) {
            Path[] javaFiles = paths.filter(p -> p.toString().endsWith(".java")).toArray(Path[]::new);
            assertTrue(javaFiles.length > 1);
            for (Path path : javaFiles) {
                String code = source(path);
                assertFalse(path.toString(), code.contains("AlertDialog"));
                assertFalse(path.toString(), code.contains("ProgressDialog"));
                assertFalse(path.toString(), code.contains("new Dialog("));
            }
        }
        String activity = source(sourceRoot().resolve("com/evohime/android/MainActivity.java"));
        assertTrue(activity.contains("new EvaDialogBuilder().setTitle(lr(\"Новая задача Улья\""));
        assertTrue(activity.contains("new EvaDialogBuilder().setTitle(lr(\"Период системных логов\""));
        assertTrue(activity.contains("new EvaDialogBuilder().setTitle(lr(\"Период технического отчёта\""));
        assertTrue(activity.contains("new EvaDialogBuilder().setTitle(lr(\"Предпросмотр отчёта\""));
        assertTrue(activity.contains("Spinner.MODE_DROPDOWN"));
        assertEquals(1, activity.split("new Spinner\\(", -1).length - 1);
        assertTrue(activity.contains("styleSpinner((Spinner)view)"));
        assertTrue(activity.contains("view instanceof CheckBox||view instanceof RadioButton"));
    }

    @Test public void androidStillOwnsPermissionAndInstallationPrompts() throws Exception {
        String activity = source(sourceRoot().resolve("com/evohime/android/MainActivity.java"));
        assertTrue(activity.contains("requestPermissions("));
        assertTrue(activity.contains("ACTION_MANAGE_UNKNOWN_APP_SOURCES"));
        assertTrue(activity.contains("USER_ACTION_REQUIRED"));
        assertTrue(activity.contains("ACTION_CREATE_DOCUMENT"));
    }
    @Test public void settingsUseProviderAccountInsteadOfGlobalRateObservations() throws Exception {
        String activity = source(sourceRoot().resolve("com/evohime/android/MainActivity.java"));
        assertTrue(activity.contains("NativeBridge.providerAccount(route.id"));
        assertFalse(activity.contains("otherProviderLimits"));
        assertTrue(activity.contains("if(row.hasReset())"));
        assertTrue(activity.contains("styleStopButton(send)"));
        assertTrue(activity.contains("setLayerSize(1,dp(18),dp(18))"));
        assertTrue(activity.contains("new HiveScheduleModels(initialRoute"));
        assertTrue(activity.contains("selection.modelAt(hiveModel.getSelectedItemPosition())"));
    }
}
