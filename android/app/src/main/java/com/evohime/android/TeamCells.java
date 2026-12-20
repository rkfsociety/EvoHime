package com.evohime.android;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.text.TextPaint;
import android.text.TextUtils;
import android.view.View;

/** Compact overview. The complete accessible roster follows the illustration. */
final class TeamCells extends View {
    private final TextPaint paint=new TextPaint(Paint.ANTI_ALIAS_FLAG);
    private final Path hex=new Path();
    private final String[] names;
    private final boolean[] busy;
    TeamCells(Context context,String[] names,boolean[] busy){
        super(context);
        this.names=names;
        this.busy=busy;
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        paint.setTextAlign(Paint.Align.CENTER);
    }
    @Override protected void onDraw(Canvas canvas){
        super.onDraw(canvas);
        float x=getWidth()/2f,y=getHeight()/2f,r=Math.min(x/2.65f,y/2.85f);
        if(r<=0)return;
        for(int i=0;i<names.length;i++){
            double angle=-Math.PI/2+i*Math.PI/3;
            cell(canvas,x+1.83f*r*(float)Math.cos(angle),y+1.83f*r*(float)Math.sin(angle),
                r,names[i],busy[i]?0xff69ffc4:0xff56dcff,false);
        }
        cell(canvas,x,y,r,"Ева",0xffa4efff,true);
    }
    private void cell(Canvas canvas,float x,float y,float r,String label,int color,boolean center){
        hex.rewind();
        for(int i=0;i<6;i++){
            double angle=i*Math.PI/3;
            float px=x+r*(float)Math.cos(angle),py=y+r*(float)Math.sin(angle);
            if(i==0)hex.moveTo(px,py);else hex.lineTo(px,py);
        }
        hex.close();
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(center?0xff10496d:0xff0a2337);
        paint.setShadowLayer(r*.17f,0,0,color);
        canvas.drawPath(hex,paint);
        paint.clearShadowLayer();
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(r*.025f);
        paint.setColor(color);
        canvas.drawPath(hex,paint);
        paint.setStyle(Paint.Style.FILL);
        paint.setTextSize(r*(center?.41f:.28f));
        String text=TextUtils.ellipsize(label,paint,1.58f*r,TextUtils.TruncateAt.END).toString();
        canvas.drawText(text,x,y-(paint.ascent()+paint.descent())/2,paint);
    }
}
