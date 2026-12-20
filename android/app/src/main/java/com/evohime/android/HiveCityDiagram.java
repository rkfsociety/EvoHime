package com.evohime.android;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.view.MotionEvent;
import android.view.View;
import android.widget.TextView;

/** Schematic overview of counts, not a topology or a simulated dispatch network. */
final class HiveCityDiagram extends View {
    private final Paint paint=new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path=new Path();
    private final HiveDiagramModel agents;
    private final int sectors,modules;
    private final boolean queenWorking;
    HiveCityDiagram(Context context,HiveDiagramModel agents,int sectors,int modules,boolean queenWorking){
        super(context);
        this.agents=agents;this.sectors=sectors;this.modules=modules;this.queenWorking=queenWorking;
        // Exact counts and the diagram caption are accessible in adjacent native text views.
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }
    private int selected=-1;
    private TextView details;

    void bindDetails(TextView view){
        details=view;
        view.setAccessibilityLiveRegion(ACCESSIBILITY_LIVE_REGION_POLITE);
        view.setOnClickListener(v->select((selected+1)%agents.colors.length));
        setClickable(true);
    }

    private void select(int index){
        selected=index;
        details.setText(agents.detail(index)+"\nСледующий агент ›");
        invalidate();
    }

    @Override public boolean onTouchEvent(MotionEvent event){
        if(details==null)return super.onTouchEvent(event);
        float unit=Math.min(getWidth(),getHeight())/2.2f;
        if(unit<=0)return false;
        int index=agents.hit((event.getX()-getWidth()/2f)/unit,(event.getY()-getHeight()/2f)/unit);
        if(event.getActionMasked()==MotionEvent.ACTION_DOWN)return index>=0;
        if(event.getActionMasked()==MotionEvent.ACTION_UP&&index>=0){
            select(index);
            performClick();
        }
        return true;
    }

    @Override public boolean performClick(){
        super.performClick();
        return true;
    }

    @Override protected void onDraw(Canvas canvas){
        super.onDraw(canvas);
        float cx=getWidth()/2f,cy=getHeight()/2f;
        float unit=Math.min(getWidth(),getHeight())/2.2f;
        if(unit<=0)return;
        paint.setStyle(Paint.Style.FILL);
        paint.setShader(new android.graphics.RadialGradient(cx,cy,unit,new int[]{0x283b8eb8,0x0d1b617a,0x001b617a},null,android.graphics.Shader.TileMode.CLAMP));
        canvas.drawCircle(cx,cy,unit,paint);paint.setShader(null);
        hex(canvas,cx,cy,unit,0x202c5270);
        hex(canvas,cx,cy,unit*.78f,0x3024385b);
        hex(canvas,cx,cy,unit*.50f,0x302b647a);
        paint.setStrokeWidth(Math.max(1f,unit*.012f));paint.setStyle(Paint.Style.STROKE);
        hex(canvas,cx,cy,unit,0xbf64c8ff);
        hex(canvas,cx,cy,unit*.78f,0x8064c8ff);
        hex(canvas,cx,cy,unit*.50f,0x9064c8ff);
        ring(canvas,cx,cy,unit*.37f,unit*.036f,agents.colors.length,0xff91d8ee,0);
        ring(canvas,cx,cy,unit*.62f,unit*.047f,sectors,0xffb7aaff,1);
        ring(canvas,cx,cy,unit*.88f,unit*.04f,modules,0xff80dfb4,2);
        paint.setStyle(Paint.Style.FILL);
        int coreColor=queenWorking?0xff80dfb4:0xff64c8ff;
        hex(canvas,cx,cy,unit*.26f,queenWorking?0xff28564f:0xff214758);
        paint.setStyle(Paint.Style.STROKE);paint.setStrokeWidth(unit*.012f);
        hex(canvas,cx,cy,unit*.31f,0x505cbbd5);
        paint.setStrokeWidth(unit*.025f);
        hex(canvas,cx,cy,unit*.26f,coreColor);
        paint.setStyle(Paint.Style.FILL);
        paint.setShader(new android.graphics.RadialGradient(cx,cy,unit*.16f,new int[]{coreColor,0x007ed7ec},null,android.graphics.Shader.TileMode.CLAMP));
        canvas.drawCircle(cx,cy,unit*.16f,paint);paint.setShader(null);
        paint.setColor(0xffe6faff);canvas.drawCircle(cx,cy,unit*.064f,paint);
    }
    private void ring(Canvas canvas,float cx,float cy,float radius,float size,int count,int color,int kind){
        int n=HiveDiagramModel.markers(count);
        paint.setStyle(Paint.Style.FILL);paint.setColor(color);
        for(int i=0;i<n;i++){
            double angle=HiveDiagramModel.angle(i,n);
            float x=cx+radius*(float)Math.cos(angle),y=cy+radius*(float)Math.sin(angle);
            if(kind==1)hex(canvas,x,y,size*1.35f,color);
            else if(kind==2)canvas.drawRoundRect(x-size,y-size,x+size,y+size,size*.3f,size*.3f,paint);
            else {
                if(i==selected){
                    paint.setColor(0xffffffff);
                    paint.setStyle(Paint.Style.STROKE);
                    paint.setStrokeWidth(size*.36f);
                    canvas.drawCircle(x,y,size*2.15f,paint);
                    paint.setStyle(Paint.Style.FILL);
                }
                if(i<agents.busy){
                    paint.setColor(0xff80dfb4);
                    paint.setStyle(Paint.Style.STROKE);
                    paint.setStrokeWidth(size*.32f);
                    canvas.drawCircle(x,y,size*1.52f,paint);
                    paint.setStyle(Paint.Style.FILL);
                }
                paint.setColor(agents.colors[i]);
                canvas.drawCircle(x,y,size,paint);
            }
        }
    }
    private void hex(Canvas canvas,float cx,float cy,float radius,int color){
        path.reset();
        for(int i=0;i<6;i++){
            double angle=Math.PI*i/3-Math.PI/2;
            float x=cx+radius*(float)Math.cos(angle),y=cy+radius*(float)Math.sin(angle);
            if(i==0)path.moveTo(x,y);else path.lineTo(x,y);
        }
        path.close();paint.setColor(color);canvas.drawPath(path,paint);
    }
}
