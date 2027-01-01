package com.evohime.android;

import java.io.File;

/** Process-local single-flight and handoff for a user-started APK download. */
final class AndroidUpdateDownload {
    enum Stage { IDLE, DOWNLOADING, READY, FAILED }

    static final class Snapshot {
        final Stage stage;
        final AndroidUpdate candidate;
        final int percent;
        final File file;
        Snapshot(Stage stage,AndroidUpdate candidate,int percent,File file){
            this.stage=stage;this.candidate=candidate;this.percent=percent;this.file=file;
        }
    }

    private Stage stage=Stage.IDLE;
    private AndroidUpdate candidate;
    private int percent;
    private File file;

    synchronized boolean begin(AndroidUpdate next){
        if(stage==Stage.DOWNLOADING||stage==Stage.READY)return false;
        candidate=next;percent=0;file=null;stage=Stage.DOWNLOADING;return true;
    }
    synchronized void progress(AndroidUpdate owner,int value){
        if(stage==Stage.DOWNLOADING&&sameCandidate(candidate,owner))percent=Math.max(0,Math.min(100,value));
    }
    synchronized boolean complete(AndroidUpdate owner,File result){
        if(stage!=Stage.DOWNLOADING||!sameCandidate(candidate,owner))return false;
        file=result;percent=100;stage=Stage.READY;return true;
    }
    synchronized void fail(AndroidUpdate owner){
        if(stage==Stage.DOWNLOADING&&sameCandidate(candidate,owner)){file=null;stage=Stage.FAILED;}
    }
    synchronized Snapshot snapshot(){return new Snapshot(stage,candidate,percent,file);}
    synchronized Snapshot takeReady(){
        if(stage!=Stage.READY)return null;
        Snapshot ready=new Snapshot(stage,candidate,percent,file);
        reset();
        return ready;
    }
    synchronized Snapshot takeFailed(){
        if(stage!=Stage.FAILED)return null;
        Snapshot failed=new Snapshot(stage,candidate,percent,null);
        reset();
        return failed;
    }
    private void reset(){stage=Stage.IDLE;candidate=null;file=null;percent=0;}
    static boolean isCurrentNewerCandidate(AndroidUpdate failed,AndroidUpdate current,String installedVersion){
        return sameCandidate(failed,current)&&current.isNewerThan(installedVersion);
    }
    private static boolean sameCandidate(AndroidUpdate left,AndroidUpdate right){
        return left!=null&&right!=null&&left.version.equals(right.version)&&left.size==right.size
            &&left.digest.equals(right.digest)&&left.assetId==right.assetId&&left.manifestAssetId==right.manifestAssetId;
    }
}
