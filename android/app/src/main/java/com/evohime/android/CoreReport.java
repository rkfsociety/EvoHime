package com.evohime.android;

final class CoreReport {
    private CoreReport() {}
    static int state(String report) {
        if(report==null)return -1;
        for(String line:report.split("\\n")){
            if(line.matches("Core [^:]+: running"))return 1;
            if(line.equals("Core: stopped"))return 0;
        }
        return -1;
    }
    static String storage(String report){
        if(report!=null)for(String line:report.split("\\n"))if(line.equals("Rust / SQLite: OK"))return "Хранилище: готово";
        return "Хранилище: состояние не подтверждено";
    }
    static String hive(String report){
        if(report!=null)for(String line:report.split("\\n")){
            if(line.startsWith("Hive: storage ready (schema "))return "Улей: хранилище готово";
            if(line.equals("Hive: stopped"))return "Улей: остановлен";
        }
        return "Улей: состояние не подтверждено";
    }
}
