package com.evohime.android;

import android.content.ContentProvider;
import android.content.ContentValues;
import android.content.Context;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.UUID;

/** Read-only, temporary access to individual chat exports through Android's share sheet. */
public final class ChatExportProvider extends ContentProvider {
    // Plain-text sharing targets can receive the .md attachment on more Android apps.
    static final String MIME="text/plain";
    private static final String DIRECTORY="chat-exports";
    private static final long RETENTION_MS=24L*60*60*1000;

    static Uri write(Context context,String markdown) throws IOException {
        return write(context,markdown,"chat");
    }

    static synchronized Uri write(Context context,String markdown,String kind) throws IOException {
        if(!"chat".equals(kind)&&!"diagnostics".equals(kind)&&!"developer".equals(kind))throw new IOException("Invalid export kind");
        File directory=new File(context.getCacheDir(),DIRECTORY);
        if(!directory.isDirectory()&&!directory.mkdirs())throw new IOException("Export directory unavailable");
        File[] old=directory.listFiles();
        if(old!=null)for(File file:old){
            if(file.isFile()&&file.lastModified()<System.currentTimeMillis()-RETENTION_MS)file.delete();
        }
        String token=UUID.randomUUID().toString();
        File file=new File(directory,("developer".equals(kind)?"developer-":"")+token+".md");
        try {
            java.nio.file.Files.write(file.toPath(),markdown.getBytes(StandardCharsets.UTF_8));
        }catch(IOException e){file.delete();throw e;}
        return new Uri.Builder().scheme("content").authority(context.getPackageName()+".chat-export")
            .appendPath(token).appendPath("EvoHime-"+kind+"-"+System.currentTimeMillis()+".md").build();
    }

    /** Clears only private developer-report share copies, never chat exports. */
    static synchronized boolean clearDeveloperReports(Context context){
        File directory=new File(context.getCacheDir(),DIRECTORY);
        if(!directory.isDirectory())return true;
        File[] files=directory.listFiles((dir,name)->name.matches("developer-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\\.md"));
        if(files==null)return false;
        boolean ok=true;for(File file:files)if(file.isFile()&&!file.delete()&&file.exists())ok=false;
        return ok;
    }

    @Override public boolean onCreate(){return true;}

    private File resolve(Uri uri){
        Context context=getContext();
        if(context==null||!"content".equals(uri.getScheme())
            ||!(context.getPackageName()+".chat-export").equals(uri.getAuthority())
            ||uri.getPathSegments().size()!=2)throw new IllegalArgumentException("Invalid export URI");
        String token=uri.getPathSegments().get(0),name=uri.getPathSegments().get(1);
        if(!token.matches("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
            ||!name.matches("EvoHime-(chat|diagnostics|developer)-[0-9]+\\.md"))throw new IllegalArgumentException("Invalid export URI");
        return new File(new File(context.getCacheDir(),DIRECTORY),(name.startsWith("EvoHime-developer-")?"developer-":"")+token+".md");
    }

    @Override public String getType(Uri uri){resolve(uri);return MIME;}

    @Override public ParcelFileDescriptor openFile(Uri uri,String mode) throws FileNotFoundException {
        if(!"r".equals(mode))throw new FileNotFoundException("Read only");
        return ParcelFileDescriptor.open(resolve(uri),ParcelFileDescriptor.MODE_READ_ONLY);
    }

    @Override public Cursor query(Uri uri,String[] projection,String selection,String[] args,String sortOrder){
        File file=resolve(uri);
        String[] columns=projection==null?new String[]{OpenableColumns.DISPLAY_NAME,OpenableColumns.SIZE}:projection;
        MatrixCursor cursor=new MatrixCursor(columns,1);
        if(file.isFile()){
            ArrayList<Object> row=new ArrayList<>(columns.length);
            for(String column:columns){
                if(OpenableColumns.DISPLAY_NAME.equals(column))row.add(uri.getLastPathSegment());
                else if(OpenableColumns.SIZE.equals(column))row.add(file.length());
                else row.add(null);
            }
            cursor.addRow(row);
        }
        return cursor;
    }

    @Override public Uri insert(Uri uri,ContentValues values){throw new UnsupportedOperationException();}
    @Override public int update(Uri uri,ContentValues values,String selection,String[] args){throw new UnsupportedOperationException();}
    @Override public int delete(Uri uri,String selection,String[] args){throw new UnsupportedOperationException();}
}
