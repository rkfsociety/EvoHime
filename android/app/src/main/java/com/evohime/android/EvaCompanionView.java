package com.evohime.android;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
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

/** Small, locally drawn companion; animation ceases when hidden/detached. */
final class EvaCompanionView extends View {
    private final Paint p=new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path=new Path();
    private final LinearGradient hair=new LinearGradient(24,7,90,103,new int[]{0xfff3edff,0xffb9b1e2,0xff6d83b7},null,Shader.TileMode.CLAMP);
    private final LinearGradient coat=new LinearGradient(20,99,100,140,0xff30445c,0xff141e30,Shader.TileMode.CLAMP);
    private EvaCompanionState mood=EvaCompanionState.IDLE;
    private float intensity=.5f,lookX,lookY;
    private final long began=SystemClock.uptimeMillis();
    private PopupWindow bubble;
    private boolean animationEnabled=true;
    private static final long IDLE_SLEEP_MS=45000;
    private long idleSince=SystemClock.uptimeMillis();
    private boolean resting(){return mood==EvaCompanionState.IDLE&&SystemClock.uptimeMillis()-idleSince>=IDLE_SLEEP_MS;}
    private final Runnable idleRest=()->invalidate();
    private void resetIdle(){idleSince=SystemClock.uptimeMillis();removeCallbacks(idleRest);if(isShown()&&mood==EvaCompanionState.IDLE)postDelayed(idleRest,IDLE_SLEEP_MS);}
    EvaCompanionView(Context context){super(context);setFocusable(true);setClickable(true);setCompanionState(EvaCompanionState.IDLE);}
    private int dp(int value){return Math.round(value*getResources().getDisplayMetrics().density);}
    void setCompanionState(EvaCompanionState state){
        if(state==null)return;boolean changed=mood!=state;mood=state;if(changed)resetIdle();setContentDescription(state.label("en".equals(java.util.Locale.getDefault().getLanguage())));invalidate();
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
        // Chest/coat breath independently of the face.
        c.save();float breath=motion?1f+.027f*intensity*(float)Math.sin(seconds*1.65):1f;c.scale(1,breath,60,135);
        begin(22,135);q(19,105,44,99);line(48,87);line(72,87);line(77,99);q(104,105,100,135);close();shade(c,coat);stroke(c,0xff526785,1.5f);
        begin(47,94);q(60,104,73,94);line(82,107);line(67,135);line(53,135);line(38,107);close();fill(c,0xff19263c);
        begin(47,96);line(55,120);line(60,128);line(65,120);line(73,96);stroke(c,0xff7ea7e2,2);
        begin(25,121);line(40,109);stroke(c,0xff8bdff1,2);begin(95,121);line(80,109);stroke(c,0xff8bdff1,2);
        if(mood==EvaCompanionState.WORKING||mood==EvaCompanionState.HIVE){begin(88,128);q(100,119,100,105);line(107,103);line(111,112);q(106,132,94,137);close();fill(c,0xff31455e);stroke(c,0xff607da4,1);}
        c.restore();
        c.save();if(motion){c.translate(lookX*3*intensity,lookY*2*intensity);if(mood==EvaCompanionState.WAITING)c.rotate(-2,60,94);}
        // Separate rear hair layer with gentle sway.
        c.save();if(motion)c.rotate((float)Math.sin(seconds*1.5)*1.5f*intensity,60,26);
        begin(23,31);q(15,48,19,77);q(12,91,25,103);line(39,95);line(82,95);q(106,88,102,59);q(106,32,84,19);line(36,18);close();shade(c,hair);stroke(c,0xff7f79bb,1.5f);c.restore();
        begin(45,85);line(45,97);q(60,106,75,97);line(75,85);close();fill(c,0xffefc7c7);
        begin(31,51);q(32,24,61,24);q(91,24,91,54);line(91,65);q(91,88,61,98);q(31,88,31,64);close();fill(c,0xffffddd0);stroke(c,0xffb88bb0,1.3f);
        ellipse(c,27,61,35,75,0xffefc3c6);ellipse(c,87,61,95,75,0xffefc3c6);
        begin(32,54);q(40,48,48,50);stroke(c,0xff976c9a,1.6f);begin(71,50);q(79,48,87,54);stroke(c,0xff976c9a,1.6f);
        float blink=resting()?.10f:motion&&seconds%5.3f>4.95f&&seconds%5.3f<5.12f?.10f:1;
        c.save();c.scale(1,blink,60,63);
        begin(35,61);q(44,54,54,62);q(45,74,35,65);close();fill(c,0xfffff5ff);stroke(c,0xff543858,1.3f);
        begin(67,62);q(77,54,86,61);line(86,65);q(77,74,67,62);close();fill(c,0xfffff5ff);stroke(c,0xff543858,1.3f);
        c.save();if(motion)c.translate(lookX*1.2f*intensity,lookY*.7f*intensity);
        ellipse(c,40,57,50,69,0xff9e76dc);ellipse(c,72,57,82,69,0xff9e76dc);ellipse(c,43,59,47,67,0xff332653);ellipse(c,75,59,79,67,0xff332653);ellipse(c,41,58,45,62,Color.WHITE);ellipse(c,73,58,77,62,Color.WHITE);c.restore();c.restore();
        begin(60,68);line(58,73);line(62,74);stroke(c,0xffd6a2a3,1.2f);
        ellipse(c,31,75,43,79,0xfff3b4bd);ellipse(c,78,75,90,79,0xfff3b4bd);
        begin(49,81);if(mood==EvaCompanionState.ERROR||mood==EvaCompanionState.OFFLINE)q(60,76,71,81);
        else if(mood==EvaCompanionState.SPEAKING){q(60,77,71,81);q(60,88+(motion?(float)Math.sin(seconds*12)*intensity:0),49,81);close();fill(c,0xff9b5670);}
        else q(60,89,71,81);stroke(c,0xffa56d84,1.8f);
        begin(22,52);q(14,15,46,12);q(58,-1,79,11);q(109,18,98,57);line(91,73);line(87,41);q(79,30,72,26);q(71,43,55,51);line(61,29);q(49,50,33,55);line(29,69);close();shade(c,hair);stroke(c,0xff8a82bc,1.4f);
        begin(29,40);q(35,18,52,15);stroke(c,0xfff8f2ff,2);begin(36,40);q(57,20,57,13);stroke(c,0xfff8f2ff,2);begin(74,14);q(96,29,94,48);stroke(c,0xfff8f2ff,2);
        begin(84,26);line(96,34);line(89,46);line(77,38);close();fill(c,0xff233956);stroke(c,0xff8195e0,1.5f);begin(84,30);line(91,35);line(87,41);line(81,37);close();fill(c,0xffe49cff);stroke(c,0xff61ddf3,1);
        c.restore();
        int status=mood==EvaCompanionState.ERROR?0xffdd8791:mood==EvaCompanionState.WAITING?0xffe6bc72:mood==EvaCompanionState.HIVE?0xffc09af2:mood==EvaCompanionState.SUCCESS||mood==EvaCompanionState.SPEAKING?0xff66c6ac:mood==EvaCompanionState.IDLE||mood==EvaCompanionState.OFFLINE?0xff748298:0xff8da9ec;
        ellipse(c,104,124,116,136,status);c.restore();
        if(motion&&isShown()&&getWindowVisibility()==VISIBLE)postInvalidateDelayed(mood==EvaCompanionState.IDLE?100:50);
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
        TextView text=new TextView(getContext());text.setText(getContentDescription());text.setTextSize(13);text.setTextColor(0xffe7edff);text.setPadding(dp(9),dp(6),dp(9),dp(6));text.setBackgroundColor(0xff293a54);
        final PopupWindow local=new PopupWindow(text,android.view.ViewGroup.LayoutParams.WRAP_CONTENT,android.view.ViewGroup.LayoutParams.WRAP_CONTENT,false);
        local.setInputMethodMode(PopupWindow.INPUT_METHOD_NOT_NEEDED);local.setOutsideTouchable(true);if(isAttachedToWindow()){bubble=local;local.showAsDropDown(this,0,-getHeight()-dp(36),Gravity.START);postDelayed(()->{if(bubble==local){local.dismiss();bubble=null;}},1800);}return true;
    }
    @Override protected void onWindowVisibilityChanged(int visibility){super.onWindowVisibilityChanged(visibility);if(visibility==VISIBLE){resetIdle();invalidate();}else{removeCallbacks(idleRest);dismissBubble();}}
    @Override protected void onVisibilityChanged(View changed,int visibility){super.onVisibilityChanged(changed,visibility);if(visibility==VISIBLE){resetIdle();invalidate();}else{removeCallbacks(idleRest);dismissBubble();}}
    @Override protected void onDetachedFromWindow(){removeCallbacks(idleRest);dismissBubble();super.onDetachedFromWindow();}
    private void dismissBubble(){if(bubble!=null){bubble.dismiss();bubble=null;}}
}
