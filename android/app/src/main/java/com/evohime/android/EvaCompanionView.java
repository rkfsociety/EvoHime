package com.evohime.android;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.PorterDuff;
import android.graphics.PorterDuffXfermode;
import android.graphics.Rect;
import android.graphics.RectF;
import android.graphics.Color;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.Shader;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.widget.PopupWindow;
import android.widget.TextView;

/** Canonical bundled portrait with a vector fallback; animation ceases when hidden/detached. */
final class EvaCompanionView extends View {
    private final Paint p=new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path=new Path();
    private final Paint portraitPaint=new Paint(Paint.ANTI_ALIAS_FLAG|Paint.FILTER_BITMAP_FLAG);
    private final Paint portraitMask=new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path portraitSilhouette=new Path();
    private final Rect portraitSource=new Rect(250,90,824,760);
    private final RectF portraitDestination=new RectF(0,0,120,140);
    private Bitmap portrait;
    private boolean portraitLoadAttempted;
    private void loadPortrait(){
        if(portraitLoadAttempted)return;
        portraitLoadAttempted=true;
        // Exact same packaged JPG as the Windows updater; neither network nor model is involved.
        try{
            BitmapFactory.Options options=new BitmapFactory.Options();options.inScaled=false;
            Bitmap candidate=BitmapFactory.decodeResource(getResources(),R.drawable.eva_companion_portrait,options);
            if(candidate==null||candidate.getWidth()!=1040||candidate.getHeight()!=760)return;
            portrait=candidate;
            // The same presentation-only silhouette as the desktop crop (120×140).
            float[] outline={
                52.89f,10.66f, 57.28f,11.07f, 60.84f,13.16f, 65.02f,11.49f, 70.24f,11.70f, 76.52f,14.00f,
                83.00f,17.76f, 89.69f,22.78f, 94.91f,29.25f, 99.72f,36.57f, 103.48f,44.72f, 105.99f,52.45f,
                109.34f,61.01f, 113.10f,68.33f, 115.40f,74.39f, 115.40f,78.99f, 113.10f,82.75f, 111.01f,84.21f,
                109.76f,88.18f, 107.25f,91.73f, 103.07f,95.70f, 98.89f,99.67f, 95.96f,102.81f, 93.45f,106.36f,
                95.33f,108.87f, 91.99f,108.66f, 88.85f,109.91f, 83.41f,110.12f, 79.44f,110.96f, 80.07f,115.76f,
                83.62f,119.10f, 89.06f,122.03f, 96.17f,123.70f, 104.11f,125.37f, 110.38f,128.51f, 114.77f,133.31f,
                118.12f,140.00f, 8.36f,140.00f, 9.83f,133.94f, 13.80f,128.72f, 19.02f,125.16f, 25.51f,123.49f,
                33.66f,122.03f, 42.65f,118.90f, 47.46f,114.93f, 48.71f,110.33f, 45.57f,112.63f, 41.81f,114.09f,
                35.96f,114.93f, 31.36f,115.34f, 26.13f,113.88f, 21.32f,110.96f, 16.93f,108.24f, 15.26f,111.16f,
                12.54f,110.96f, 9.20f,108.66f, 7.11f,104.90f, 6.48f,100.72f, 3.97f,97.16f, 2.93f,93.19f,
                3.76f,88.81f, 5.85f,84.00f, 6.69f,79.40f, 5.64f,74.60f, 6.69f,70.00f, 9.41f,65.40f,
                11.92f,60.81f, 14.43f,53.91f, 17.56f,45.76f, 21.32f,38.24f, 25.71f,31.76f, 30.94f,25.70f,
                37.21f,19.43f, 44.53f,14.63f, 48.92f,12.33f
            };
            portraitSilhouette.moveTo(outline[0],outline[1]);
            for(int i=2;i<outline.length;i+=2)portraitSilhouette.lineTo(outline[i],outline[i+1]);
            portraitSilhouette.close();
            portraitMask.setShader(new LinearGradient(0,0,0,140,
                new int[]{Color.BLACK,Color.BLACK,Color.TRANSPARENT},new float[]{0f,.84f,1f},Shader.TileMode.CLAMP));
            portraitMask.setXfermode(new PorterDuffXfermode(PorterDuff.Mode.DST_IN));
        }catch(RuntimeException ignored){portrait=null;}
    }
    private void drawPortrait(Canvas c,boolean motion,float seconds){
        c.save();
        if(motion){
            c.translate(lookX*3*intensity,lookY*2*intensity);
            c.rotate((float)Math.sin(seconds*1.53)*.65f*intensity,60,129);
            float breath=1f+.018f*intensity*(.5f+.5f*(float)Math.sin(seconds*1.53));
            c.scale(breath,breath,60,129);
        }
        c.clipPath(portraitSilhouette);
        int layer=c.saveLayer(0,0,120,140,null);
        portraitPaint.setAlpha(resting()?217:mood==EvaCompanionState.OFFLINE?184:255);
        c.drawBitmap(portrait,portraitSource,portraitDestination,portraitPaint);
        c.drawRect(0,0,120,140,portraitMask);
        c.restoreToCount(layer);c.restore();
    }
    private void drawStatus(Canvas c){
        int status=mood==EvaCompanionState.ERROR?0xffdd8791:mood==EvaCompanionState.WAITING?0xffe6bc72:mood==EvaCompanionState.HIVE?0xffc09af2:mood==EvaCompanionState.SUCCESS||mood==EvaCompanionState.SPEAKING?0xff66c6ac:mood==EvaCompanionState.IDLE||mood==EvaCompanionState.OFFLINE?0xff748298:0xff8d82e8;
        ellipse(c,104,124,116,136,status);
    }
    private void scheduleFrame(boolean motion){
        if(motion&&isShown()&&getWindowVisibility()==VISIBLE)postInvalidateDelayed(mood==EvaCompanionState.IDLE?100:50);
    }
    private final LinearGradient hair=new LinearGradient(24,7,90,103,new int[]{0xfff3edff,0xffb9b1e2,0xff6d83b7},null,Shader.TileMode.CLAMP);
    private final LinearGradient coat=new LinearGradient(20,99,100,140,0xff4d4166,0xff211c35,Shader.TileMode.CLAMP);
    private EvaCompanionState mood=EvaCompanionState.IDLE;
    private float intensity=.5f,lookX,lookY;
    private final long began=SystemClock.uptimeMillis();
    private PopupWindow bubble;
    private TextView speechLabel;
    private long lastSpeechAt=-1;
    private final Runnable hideSpeech=()->{if(speechLabel!=null)speechLabel.setVisibility(GONE);};
    private final Runnable showSpeech=()->{
        if(speechLabel==null||!isAttachedToWindow()||!isShown()||getWindowVisibility()!=VISIBLE||!mood.announces())return;
        long now=SystemClock.uptimeMillis();
        if(!mood.importantSpeech()&&lastSpeechAt>=0&&now-lastSpeechAt<6000)return;
        lastSpeechAt=now;
        speechLabel.setText(getContentDescription());
        speechLabel.setVisibility(VISIBLE);
        postDelayed(hideSpeech,3200);
    };
    void setSpeechLabel(TextView label){cancelSpeech();speechLabel=label;if(label!=null)label.setVisibility(GONE);}
    private void cancelSpeech(){if(showSpeech!=null)removeCallbacks(showSpeech);if(hideSpeech!=null)removeCallbacks(hideSpeech);if(speechLabel!=null)speechLabel.setVisibility(GONE);}
    private void scheduleSpeech(){
        cancelSpeech();
        if(speechLabel!=null&&isAttachedToWindow()&&isShown()&&getWindowVisibility()==VISIBLE&&mood.announces())
            postDelayed(showSpeech,mood.importantSpeech()?150:450);
    }
    private boolean animationEnabled=true;
    private static final long IDLE_SLEEP_MS=45000;
    private long idleSince=SystemClock.uptimeMillis();
    private boolean resting(){return mood==EvaCompanionState.IDLE&&SystemClock.uptimeMillis()-idleSince>=IDLE_SLEEP_MS;}
    private final Runnable idleRest=()->invalidate();
    private void resetIdle(){idleSince=SystemClock.uptimeMillis();removeCallbacks(idleRest);if(isShown()&&mood==EvaCompanionState.IDLE)postDelayed(idleRest,IDLE_SLEEP_MS);}
    EvaCompanionView(Context context){super(context);setFocusable(true);setClickable(true);setCompanionState(EvaCompanionState.IDLE);}
    private int dp(int value){return Math.round(value*getResources().getDisplayMetrics().density);}
    void setCompanionState(EvaCompanionState state){
        if(state==null)return;boolean changed=mood!=state;mood=state;if(changed)resetIdle();setContentDescription(state.label("en".equals(java.util.Locale.getDefault().getLanguage())));if(changed)scheduleSpeech();invalidate();
    }
    void configure(float strength,boolean enabled){
        intensity=Math.max(0,Math.min(1,strength));animationEnabled=enabled;if(!moves()){lookX=0;lookY=0;}invalidate();
    }
    private boolean moves(){return animationEnabled&&intensity>0&&mood!=EvaCompanionState.OFFLINE&&!resting()&&ValueAnimator.areAnimatorsEnabled();}
    private void begin(float x,float y){path.reset();path.moveTo(x,y);}
    private void q(float x,float y,float a,float b){path.quadTo(x,y,a,b);}
    private void line(float x,float y){path.lineTo(x,y);}
    private void close(){path.close();}
    private void color(int c){p.setShader(null);p.setColor(c);p.setStyle(Paint.Style.FILL);}
    private void fill(Canvas c,int value){color(value);c.drawPath(path,p);}
    private void shade(Canvas c,Shader shader){p.setStyle(Paint.Style.FILL);p.setShader(shader);c.drawPath(path,p);p.setShader(null);}
    private void stroke(Canvas c,int value,float width){color(value);p.setStyle(Paint.Style.STROKE);p.setStrokeWidth(width);p.setStrokeCap(Paint.Cap.ROUND);p.setStrokeJoin(Paint.Join.ROUND);c.drawPath(path,p);p.setStyle(Paint.Style.FILL);}
    private void ellipse(Canvas c,float l,float t,float r,float b,int value){color(value);c.drawOval(l,t,r,b,p);}
    @Override protected void onDraw(Canvas c){
        super.onDraw(c);if(getWidth()==0||getHeight()==0)return;
        float scale=Math.min(getWidth()/120f,getHeight()/140f),seconds=(SystemClock.uptimeMillis()-began)/1000f;
        boolean motion=moves();
        c.save();c.translate((getWidth()-120*scale)/2f,(getHeight()-140*scale)/2f);c.scale(scale,scale);
        loadPortrait();
        if(portrait!=null){
            drawPortrait(c,motion,seconds);drawStatus(c);c.restore();scheduleFrame(motion);return;
        }
        // Fallback vector rig: chest/coat breath independently of the face.
        c.save();float breath=motion?1f+.027f*intensity*(float)Math.sin(seconds*1.65):1f;c.scale(1,breath,60,135);
        begin(22,135);q(19,105,44,99);line(48,87);line(72,87);line(77,99);q(104,105,100,135);close();shade(c,coat);stroke(c,0xff526785,1.5f);
        begin(47,94);q(60,104,73,94);line(82,107);line(67,135);line(53,135);line(38,107);close();fill(c,0xff19263c);
        begin(47,96);line(55,120);line(60,128);line(65,120);line(73,96);stroke(c,0xffb7aaff,2);
        begin(25,121);line(40,109);stroke(c,0xffc7b8ef,2);begin(95,121);line(80,109);stroke(c,0xff8bdff1,2);
        if(mood==EvaCompanionState.WORKING||mood==EvaCompanionState.HIVE){begin(88,128);q(100,119,100,105);line(107,103);line(111,112);q(106,132,94,137);close();fill(c,0xff31455e);stroke(c,0xff607da4,1);}
        c.restore();
        c.save();if(motion){c.translate(lookX*3*intensity,lookY*2*intensity);if(mood==EvaCompanionState.WAITING)c.rotate(-2,60,94);}
        // Separate rear hair layer with gentle sway.
        c.save();if(motion)c.rotate((float)Math.sin(seconds*1.5)*1.5f*intensity,60,26);
        begin(23,31);q(15,48,19,77);q(12,91,25,103);line(39,95);line(82,95);q(106,88,102,59);q(106,32,84,19);line(36,18);close();shade(c,hair);stroke(c,0xff7f79bb,1.5f);c.restore();
        begin(45,85);line(45,97);q(60,106,75,97);line(75,85);close();fill(c,0xffefc7c7);
        begin(30,50);q(32,24,61,24);q(91,24,92,52);line(91,66);q(88,88,61,98);q(34,88,31,66);close();fill(c,0xffffddd0);stroke(c,0xffb88bb0,1.3f);
        ellipse(c,27,61,35,75,0xffefc3c6);ellipse(c,87,61,95,75,0xffefc3c6);
        begin(34,53);q(43,46,51,51);stroke(c,0xff976c9a,1.6f);begin(69,51);q(78,46,86,53);stroke(c,0xff976c9a,1.6f);
        float blink=resting()?.10f:motion&&seconds%5.3f>4.95f&&seconds%5.3f<5.12f?.10f:1;
        c.save();c.scale(1,blink,60,63);
        begin(33,62);q(43,52,54,61);q(46,75,34,68);close();fill(c,0xfffff5ff);stroke(c,0xff543858,1.3f);
        begin(66,61);q(77,52,87,62);line(86,68);q(74,75,66,61);close();fill(c,0xfffff5ff);stroke(c,0xff543858,1.3f);
        c.save();if(motion)c.translate(lookX*1.2f*intensity,lookY*.7f*intensity);
        ellipse(c,39,56,51,70,0xff9e76dc);ellipse(c,71,56,83,70,0xff9e76dc);ellipse(c,42,58,48,68,0xff332653);ellipse(c,74,58,80,68,0xff332653);ellipse(c,41,58,45,62,Color.WHITE);ellipse(c,73,58,77,62,Color.WHITE);ellipse(c,47,66,49,68,0xffead9ff);ellipse(c,79,66,81,68,0xffead9ff);c.restore();c.restore();
        begin(60,68);line(58,73);line(62,74);stroke(c,0xffd6a2a3,1.2f);
        ellipse(c,32,75,42,79,0x59f3a5b2);ellipse(c,79,75,89,79,0x59f3a5b2);
        begin(49,81);if(mood==EvaCompanionState.ERROR||mood==EvaCompanionState.OFFLINE)q(60,77,71,81);
        else if(mood==EvaCompanionState.SPEAKING){q(60,77,71,81);q(60,88+(motion?(float)Math.sin(seconds*12)*intensity:0),49,81);close();fill(c,0xff9b5670);}
        else if(resting())q(60,84,71,81);else q(60,93,71,81);stroke(c,0xffa56d84,1.8f);
        begin(22,52);q(14,15,46,12);q(58,-1,79,11);q(109,18,98,57);line(92,70);line(88,39);q(79,30,72,26);q(70,40,56,48);line(61,29);q(49,47,33,51);line(28,65);close();shade(c,hair);stroke(c,0xff8a82bc,1.15f);
        begin(26,42);q(31,21,48,16);stroke(c,0xfff8f2ff,1.8f);begin(31,42);q(40,23,53,18);stroke(c,0xffd9c9f3,1);begin(36,40);q(57,20,57,13);stroke(c,0xfff8f2ff,2);begin(74,14);q(96,29,94,48);stroke(c,0xfff8f2ff,2);
        begin(84,26);line(96,34);line(89,46);line(77,38);close();fill(c,0xff233956);stroke(c,0xff8195e0,1.5f);begin(84,30);line(91,35);line(87,41);line(81,37);close();fill(c,0xffe49cff);stroke(c,0xff61ddf3,1);
        c.restore();
        drawStatus(c);c.restore();scheduleFrame(motion);
    }
    @Override public boolean onTouchEvent(MotionEvent event){
        int action=event.getActionMasked();
        if(action==MotionEvent.ACTION_DOWN||action==MotionEvent.ACTION_MOVE){
            if(action==MotionEvent.ACTION_DOWN)resetIdle();
            if(moves()){lookX=Math.max(-1,Math.min(1,event.getX()/Math.max(1,getWidth())*2-1));lookY=Math.max(-1,Math.min(1,event.getY()/Math.max(1,getHeight())*2-1));invalidate();}return true;
        }
        if(action==MotionEvent.ACTION_UP){lookX=lookY=0;invalidate();if(event.getX()>=0&&event.getX()<getWidth()&&event.getY()>=0&&event.getY()<getHeight())performClick();return true;}
        if(action==MotionEvent.ACTION_CANCEL){lookX=lookY=0;invalidate();return true;}
        return super.onTouchEvent(event);
    }
    @Override public boolean performClick(){
        super.performClick();resetIdle();invalidate();
        if(bubble!=null)bubble.dismiss();
        TextView text=new TextView(getContext());text.setText(getContentDescription());text.setTextSize(13);text.setTextColor(0xffeeeaf5);text.setPadding(dp(9),dp(6),dp(9),dp(6));text.setBackgroundColor(0xff251e30);
        final PopupWindow local=new PopupWindow(text,android.view.ViewGroup.LayoutParams.WRAP_CONTENT,android.view.ViewGroup.LayoutParams.WRAP_CONTENT,false);
        local.setInputMethodMode(PopupWindow.INPUT_METHOD_NOT_NEEDED);local.setOutsideTouchable(true);if(isAttachedToWindow()){bubble=local;local.showAsDropDown(this,0,-getHeight()-dp(36),Gravity.START);postDelayed(()->{if(bubble==local){local.dismiss();bubble=null;}},1800);}return true;
    }
    @Override protected void onWindowVisibilityChanged(int visibility){super.onWindowVisibilityChanged(visibility);if(visibility==VISIBLE){resetIdle();invalidate();}else{removeCallbacks(idleRest);dismissBubble();cancelSpeech();}}
    @Override protected void onVisibilityChanged(View changed,int visibility){super.onVisibilityChanged(changed,visibility);if(visibility==VISIBLE){resetIdle();invalidate();}else{removeCallbacks(idleRest);dismissBubble();cancelSpeech();}}
    @Override protected void onDetachedFromWindow(){removeCallbacks(idleRest);dismissBubble();cancelSpeech();super.onDetachedFromWindow();}
    private void dismissBubble(){if(bubble!=null){bubble.dismiss();bubble=null;}}
}
