package com.evohime.android;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.view.View;

/** Schematic overview of counts, not a topology or a simulated dispatch network. */
final class HiveCityDiagram extends View {
    private final Paint paint=new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path=new Path();
    private final int agents,sectors,modules;
    private final boolean queenWorking;
    HiveCityDiagram(Context context,int agents,int sectors,int modules,boolean queenWorking){
        super(context);
        this.agents=agents;this.sectors=sectors;this.modules=modules;this.queenWorking=queenWorking;
        // Exact counts and the diagram caption are accessible in adjacent native text views.
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }
    @Override protected void onDraw(Canvas canvas){
        super.onDraw(canvas);
        float cx=getWidth()/2f,cy=getHeight()/2f;
        float unit=Math.min(getWidth(),getHeight())/2.2f;
        if(unit<=0)return;
        paint.setStrokeWidth(Math.max(1f,unit*.013f));paint.setStyle(Paint.Style.STROKE);
        hex(canvas,cx,cy,unit,0x5577accb);
        hex(canvas,cx,cy,unit*.78f,0x295e799f);
        hex(canvas,cx,cy,unit*.50f,0x295e799f);
        hex(canvas,cx,cy,unit*.25f,0x295e799f);
        ring(canvas,cx,cy,unit*.36f,unit*.045f,agents,0xff91d8ee,0);
        ring(canvas,cx,cy,unit*.62f,unit*.047f,sectors,0xffb7aaff,1);
        ring(canvas,cx,cy,unit*.88f,unit*.04f,modules,0xff80dfb4,2);
        paint.setStyle(Paint.Style.FILL);
        hex(canvas,cx,cy,unit*.21f,queenWorking?0xff326b62:0xff263c54);
        paint.setStyle(Paint.Style.STROKE);paint.setStrokeWidth(unit*.025f);
        hex(canvas,cx,cy,unit*.21f,queenWorking?0xff80dfb4:0xff91d8ee);
        paint.setStyle(Paint.Style.FILL);paint.setColor(queenWorking?0xff80dfb4:0xff91d8ee);
        canvas.drawCircle(cx,cy,unit*.058f,paint);
    }
    private void ring(Canvas canvas,float cx,float cy,float radius,float size,int count,int color,int kind){
        int n=HiveDiagramModel.markers(count);
        paint.setStyle(Paint.Style.FILL);paint.setColor(color);
        for(int i=0;i<n;i++){
            double angle=2*Math.PI*i/n-Math.PI/2;
            float x=cx+radius*(float)Math.cos(angle),y=cy+radius*(float)Math.sin(angle);
            if(kind==1)hex(canvas,x,y,size*1.35f,color);
            else if(kind==2)canvas.drawRoundRect(x-size,y-size,x+size,y+size,size*.3f,size*.3f,paint);
            else canvas.drawCircle(x,y,size,paint);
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
