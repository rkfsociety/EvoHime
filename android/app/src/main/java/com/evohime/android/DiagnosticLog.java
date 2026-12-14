package com.evohime.android;

import android.content.Context;
import java.io.*;
import java.nio.charset.StandardCharsets;

/** Private, bounded diagnostic events. Never accepts arbitrary log messages. */
final class DiagnosticLog {
    static final int EXPORT_REQUEST=6041;
    private static final long LIMIT=256*1024;
    private static File root;
    enum Event {
        APP_OPEN, CORE_OK, CORE_ERROR, MODULE_OK, MODULE_ERROR, CHAT_START, CHAT_OK, CHAT_ERROR,
        MEMORY_OK, MEMORY_ERROR, UPDATE_CHECK, UPDATE_CHECK_ERROR, APK_HTTP, APK_EXPECTED_BYTES,
        APK_CONTENT_LENGTH, APK_RECEIVED_BYTES, APK_VERIFIED, APK_ERROR, INSTALL_ERROR, JAVA_CRASH
    }
    private DiagnosticLog(){}
    static synchronized void initialize(Context context){
        if(root!=null)return;
        root=context.getFilesDir();
        Thread.UncaughtExceptionHandler previous=Thread.getDefaultUncaughtExceptionHandler();
        Thread.setDefaultUncaughtExceptionHandler((thread,error)->{
            try{record(Event.JAVA_CRASH,0);}finally{
                if(previous!=null)previous.uncaughtException(thread,error);
            }
        });
    }
    static synchronized void record(Event event,long value){
        if(root==null)return;
        File file=new File(root,"android-ui-diagnostics.log");
        try(FileOutputStream output=new FileOutputStream(file,file.length()<LIMIT)){
            output.write(line(System.currentTimeMillis(),event,value).getBytes(StandardCharsets.UTF_8));
        }catch(IOException|RuntimeException ignored){}
    }
    static String line(long time,Event event,long value){return time+" "+event.name()+" "+value+"\n";}
    // Match only application-owned fixed messages. Never persist exception text.
    static int apkError(Throwable error){
        String text=error.getMessage();
        if("Размер APK не совпадает с метаданными".equals(text))return 1;
        if("Контрольная сумма SHA-256 не совпадает".equals(text))return 2;
        if("Пакет или версия APK не совпадает".equals(text))return 3;
        if("Подпись APK не совпадает".equals(text))return 4;
        if(error instanceof java.net.SocketTimeoutException)return 5;
        return 0;
    }
    static synchronized void export(File directory,OutputStream out) throws IOException {
        String header="EvoHime Android "+BuildConfig.VERSION_NAME+"\nAndroid SDK "+android.os.Build.VERSION.SDK_INT+
            "\nExport time (epoch ms): "+System.currentTimeMillis()+
            "\nAPK_ERROR codes: 1=size, 2=sha256, 3=package/version, 4=signature, 5=timeout, 0=other\n";
        out.write(header.getBytes(StandardCharsets.UTF_8));
        copyEvents(directory,"android-ui-diagnostics.log",out);
        copyEvents(directory,"android-native-diagnostics.log",out);
        out.flush();
    }
    private static void copyEvents(File directory,String name,OutputStream out) throws IOException {
        File file=new File(directory,name);
        out.write(("\n["+name+"]\n").getBytes(StandardCharsets.UTF_8));
        if(!file.isFile())return;
        try(InputStream in=new FileInputStream(file);ByteArrayOutputStream data=new ByteArrayOutputStream()){
            byte[] buffer=new byte[4096];int n;long remaining=LIMIT+512;
            while(remaining>0&&(n=in.read(buffer,0,(int)Math.min(buffer.length,remaining)))!=-1){data.write(buffer,0,n);remaining-=n;}
            for(String line:data.toString("UTF-8").split("\\n")){
                if(line.matches("[0-9]{1,20} [a-zA-Z_]{1,80} -?[0-9]{1,20}"))
                    out.write((line+"\n").getBytes(StandardCharsets.UTF_8));
            }
        }
    }
}
