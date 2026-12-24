package com.evohime.android;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.os.SystemClock;
import android.view.MotionEvent;
import android.view.ScaleGestureDetector;
import android.view.View;
import android.view.ViewConfiguration;
import android.widget.TextView;

import java.util.ArrayList;
import java.util.Map;
import java.util.Collections;

/** Mobile presentation of the existing Honeycomb map, never a dispatch simulator. */
final class HiveCityDiagram extends View {
    private static final int GOLD=0xffefc577, TEXT=0xffeeeaf5, MUTED=0xffb6aec5, PANEL=0xff1d1928;
    private static final float MIN_ZOOM=1f,MAX_ZOOM=3.5f;
    private final Paint paint=new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path=new Path();
    private final float[] moduleHsv={0f,.48f,.94f};
    private final ScaleGestureDetector pinch;
    private final int touchSlop;
    private final boolean english;
    private HiveDiagramModel model;
    private Map<String,HiveDiagramModel.Marker> markers=Collections.emptyMap();
    private HiveDiagramModel.Bounds bounds=HiveDiagramModel.bounds(markers);
    private TextView details,caption;
    private long modelAt;
    private final Runnable expireModel=()->{updateCaption();updateDetails();invalidate();};
    private String selectedId="";
    private float zoom=1,panX=0,panY=0,lastX,lastY,downX,downY;
    private boolean moved;

    HiveCityDiagram(Context context,boolean english){
        super(context);
        this.english=english;
        touchSlop=ViewConfiguration.get(context).getScaledTouchSlop();
        pinch=new ScaleGestureDetector(context,new ScaleGestureDetector.SimpleOnScaleGestureListener(){
            @Override public boolean onScaleBegin(ScaleGestureDetector d){
                moved=true;disallow(true);return true;
            }
            @Override public boolean onScale(ScaleGestureDetector d){
                zoomAt(zoom*d.getScaleFactor(),d.getFocusX(),d.getFocusY());return true;
            }
        });
        // Accessible, exact text data and zoom controls are adjacent native views.
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        setClickable(true);
    }

    private float dp(float value){return value*getResources().getDisplayMetrics().density;}
    private String tr(String ru,String en){return english?en:ru;}
    private void disallow(boolean value){if(getParent()!=null)getParent().requestDisallowInterceptTouchEvent(value);}

    void bindDetails(TextView view,TextView captionView){
        details=view;caption=captionView;
        view.setAccessibilityLiveRegion(ACCESSIBILITY_LIVE_REGION_POLITE);
        view.setOnClickListener(v->nextSelection());
        updateDetails();updateCaption();
    }

    private boolean fresh(){return model!=null&&SystemClock.elapsedRealtime()-modelAt<8000L;}
    private void updateCaption(){if(caption!=null&&model!=null){String text=model.caption(english);if(!fresh())text=tr("Последнее наблюдение · ожидается обновление","Last observation · awaiting update")+"\n"+text;if(!text.contentEquals(caption.getText()))caption.setText(text);}}

    void setModel(HiveDiagramModel next){
        if(next==null||model==null||!next.projectId.equals(model.projectId)){
            selectedId="";zoom=1;panX=panY=0;
        }
        model=next;modelAt=SystemClock.elapsedRealtime();
        removeCallbacks(expireModel);if(next!=null)postDelayed(expireModel,8000L);
        markers=next==null?Collections.emptyMap():next.markers();
        bounds=HiveDiagramModel.bounds(markers);
        if(!markers.containsKey(selectedId))selectedId="";
        clampPan();
        updateDetails();updateCaption();
        invalidate();
    }

    @Override protected void onDetachedFromWindow(){removeCallbacks(expireModel);super.onDetachedFromWindow();}
    void zoomBy(float factor){zoomAt(zoom*factor,getWidth()/2f,getHeight()/2f);}
    void fit(){zoom=1;panX=panY=0;invalidate();}
    private float baseScale(){
        return Math.max(.001f,Math.min(Math.max(1,getWidth()-dp(32))/bounds.width(),
                Math.max(1,getHeight()-dp(32))/bounds.height()));
    }
    private float scale(){return baseScale()*zoom;}
    private float centerX(){return (bounds.left+bounds.right)/2f;}
    private float centerY(){return (bounds.top+bounds.bottom)/2f;}
    private void clampPan(){
        float factor=scale();
        float maxX=Math.max(0,(bounds.width()*factor-Math.max(1,getWidth()-dp(32)))/2f);
        float maxY=Math.max(0,(bounds.height()*factor-Math.max(1,getHeight()-dp(32)))/2f);
        panX=Math.max(-maxX,Math.min(maxX,panX));panY=Math.max(-maxY,Math.min(maxY,panY));
    }
    private void zoomAt(float next,float focusX,float focusY){
        if(model==null||!Float.isFinite(next))return;
        float old=zoom;zoom=Math.max(MIN_ZOOM,Math.min(MAX_ZOOM,next));
        if(zoom==MIN_ZOOM){panX=panY=0;}
        else {
            float cx=focusX-getWidth()/2f,cy=focusY-getHeight()/2f,ratio=zoom/old;
            panX=cx+(panX-cx)*ratio;panY=cy+(panY-cy)*ratio;
        }
        clampPan();invalidate();
    }
    @Override protected void onSizeChanged(int w,int h,int oldw,int oldh){super.onSizeChanged(w,h,oldw,oldh);clampPan();}

    private void nextSelection(){
        ArrayList<String> ids=new ArrayList<>(markers.keySet());
        if(ids.isEmpty())return;
        select(ids.get((ids.indexOf(selectedId)+1)%ids.size()));
    }
    private void select(String id){selectedId=id;updateDetails();invalidate();}
    private void detailsText(String text){if(details!=null&&!text.contentEquals(details.getText()))details.setText(text);}
    private String role(String value){
        switch(value){
            case "executor":return tr("Исполнитель","Executor");
            case "analyst":return tr("Аналитик","Analyst");
            case "strategist":return tr("Стратег","Strategist");
            case "decision_coordinator":return tr("Координатор","Coordinator");
            default:return value;
        }
    }
    private void updateDetails(){
        if(details==null)return;
        HiveDiagramModel.Marker marker=markers.get(selectedId);
        String next=tr("\nСледующий объект ›","\nNext object ›");
        if(model==null){detailsText(tr("Карта пока недоступна","Map is not available yet"));details.setClickable(false);return;}
        details.setClickable(!markers.isEmpty());
        if(marker==null){detailsText(markers.isEmpty()?tr("Нет наблюдаемых объектов","No observed objects"):
                tr("Нажмите на объект карты, чтобы увидеть его состояние","Tap a map object to inspect its state")+next);return;}
        String text;
        switch(marker.kind){
            case HiveDiagramModel.QUEEN:
                text=tr("ЕВА · Королева","EVA · Queen")+" · "+(model.paused?tr("Пауза","Paused"):marker.busy?tr("Работает","Working"):tr("Ожидание","Idle"));
                break;
            case HiveDiagramModel.AGENT:
                text=marker.name+" · "+role(marker.detail)+" · "+(marker.busy?tr("Занят","Busy"):tr("Свободен","Idle"));
                break;
            case HiveDiagramModel.SECTOR:
                text=tr("Сектор","Sector")+" · "+marker.name+(marker.detail.isEmpty()?"":" · "+role(marker.detail));
                break;
            default:
                text=tr("Модуль","Module")+" · "+marker.name+(marker.detail.isEmpty()?"":" · "+marker.detail)+
                        " · "+tr("Файлов ","Files ")+marker.files;
        }
        if(!fresh())text=tr("Последнее наблюдение","Last observation")+" · "+text;
        detailsText(text+next);
    }

    @Override public boolean onTouchEvent(MotionEvent event){
        if(model==null)return false;
        pinch.onTouchEvent(event);
        switch(event.getActionMasked()){
            case MotionEvent.ACTION_DOWN:
                lastX=downX=event.getX();lastY=downY=event.getY();moved=false;
                if(zoom>MIN_ZOOM)disallow(true);
                return true;
            case MotionEvent.ACTION_POINTER_DOWN:
                moved=true;disallow(true);return true;
            case MotionEvent.ACTION_MOVE:
                if(!pinch.isInProgress()&&event.getPointerCount()==1&&zoom>1){
                    float x=event.getX(),y=event.getY();
                    if(moved||Math.hypot(x-downX,y-downY)>touchSlop){
                        moved=true;disallow(true);panX+=x-lastX;panY+=y-lastY;clampPan();invalidate();
                    }
                    lastX=x;lastY=y;
                }
                return true;
            case MotionEvent.ACTION_POINTER_UP:
                moved=true;
                int remaining=event.getActionIndex()==0?1:0;
                lastX=event.getX(remaining);lastY=event.getY(remaining);
                return true;
            case MotionEvent.ACTION_UP:
                disallow(false);
                if(!moved&&Math.hypot(event.getX()-downX,event.getY()-downY)<=touchSlop){
                    String hit=hit(event.getX(),event.getY());
                    if(hit!=null){select(hit);performClick();}
                }
                return true;
            case MotionEvent.ACTION_CANCEL:disallow(false);return true;
            default:return true;
        }
    }

    private String hit(float sx,float sy){
        float factor=scale(),x=centerX()+(sx-getWidth()/2f-panX)/factor,y=centerY()+(sy-getHeight()/2f-panY)/factor;
        String best=null;float bestDistance=Float.POSITIVE_INFINITY;
        // Agent markers are drawn over their owning sectors; prefer a real agent on a direct hit.
        for(int pass=0;pass<2;pass++){
            for(HiveDiagramModel.Marker marker:markers.values()){
                if((marker.kind==HiveDiagramModel.AGENT)!=(pass==0))continue;
                float distance=(float)Math.hypot(x-marker.x,y-marker.y);
                float limit=marker.kind==HiveDiagramModel.AGENT?Math.max(marker.radius,dp(9)/factor):marker.radius;
                if(distance<=limit&&distance<bestDistance){bestDistance=distance;best=marker.id;}
            }
            if(best!=null)return best;
        }
        return null;
    }
    @Override public boolean performClick(){super.performClick();return true;}

    @Override protected void onDraw(Canvas canvas){
        super.onDraw(canvas);
        canvas.drawColor(PANEL);
        if(model==null||markers.isEmpty()){
            paint.setStyle(Paint.Style.FILL);paint.setColor(MUTED);paint.setTextSize(dp(14));paint.setTextAlign(Paint.Align.CENTER);
            canvas.drawText(tr("Нет данных карты","No map data"),getWidth()/2f,getHeight()/2f,paint);
            return;
        }
        float factor=scale();
        canvas.save();
        canvas.translate(getWidth()/2f+panX,getHeight()/2f+panY);
        canvas.scale(factor,factor);canvas.translate(-centerX(),-centerY());
        for(HiveDiagramModel.Link edge:model.edges())drawLink(canvas,edge,factor,false);
        for(HiveDiagramModel.Marker marker:markers.values())if(marker.kind!=HiveDiagramModel.AGENT)drawCell(canvas,marker,factor);
        if(fresh())for(HiveDiagramModel.Link pulse:model.dispatches())drawLink(canvas,pulse,factor,true);
        for(HiveDiagramModel.Marker marker:markers.values())if(marker.kind==HiveDiagramModel.AGENT)drawAgent(canvas,marker,factor);
        HiveDiagramModel.Marker selected=markers.get(selectedId);
        if(selected!=null){
            paint.setStyle(Paint.Style.STROKE);paint.setColor(TEXT);paint.setStrokeWidth(dp(2)/factor);
            if(selected.kind==HiveDiagramModel.AGENT)canvas.drawCircle(selected.x,selected.y,selected.radius+dp(4)/factor,paint);
            else hex(canvas,selected.x,selected.y,selected.radius+dp(3)/factor);
        }
        canvas.restore();
        // Pulses animate only while the native snapshot actually contains an active dispatch,
        // never as a percentage of delivery or in an inactive/paused city.
        if(isShown()&&fresh()&&!model.paused&&!model.dispatches().isEmpty()&&ValueAnimator.areAnimatorsEnabled())postInvalidateDelayed(33);
    }
    private void drawLink(Canvas canvas,HiveDiagramModel.Link link,float factor,boolean pulse){
        HiveDiagramModel.Marker from=model.endpoint(markers,link,true),to=model.endpoint(markers,link,false);
        if(from==null||to==null)return;
        int color=link.kind.equals("file_access")?("write".equals(link.access)?0xffffba85:0xff91d8ee):
                link.kind.equals("analysis")?0xffb7aaff:link.kind.equals("report")?0xff80dfb4:GOLD;
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(dp(pulse?1.8f:1f)/factor);
        paint.setColor(pulse?color:link.active&&fresh()?0x9980dfb4:0x506f7794);
        canvas.drawLine(from.x,from.y,to.x,to.y,paint);
        if(pulse){
            float phase=ValueAnimator.areAnimatorsEnabled()?(SystemClock.uptimeMillis()%1500L)/1500f:.5f;
            float x=from.x+(to.x-from.x)*phase,y=from.y+(to.y-from.y)*phase;
            paint.setStyle(Paint.Style.FILL);paint.setColor(color);
            canvas.drawCircle(x,y,dp(3.2f)/factor,paint);
        }
    }
    private void drawCell(Canvas canvas,HiveDiagramModel.Marker marker,float factor){
        int color=marker.color;
        if(marker.kind==HiveDiagramModel.MODULE){moduleHsv[0]=marker.hue;color=Color.HSVToColor(moduleHsv);}
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(marker.kind==HiveDiagramModel.QUEEN?0xff4a3828:(color&0x00ffffff)|0x2a000000);
        hex(canvas,marker.x,marker.y,marker.radius);
        paint.setStyle(Paint.Style.STROKE);paint.setColor(color);paint.setStrokeWidth(dp(marker.kind==HiveDiagramModel.QUEEN?2.3f:1.2f)/factor);
        hex(canvas,marker.x,marker.y,marker.radius);
        if(marker.kind==HiveDiagramModel.QUEEN){
            paint.setStyle(Paint.Style.FILL);paint.setColor(GOLD);
            hex(canvas,marker.x,marker.y,.28f);
            if(marker.busy&&fresh()){paint.setStyle(Paint.Style.STROKE);paint.setColor(0x99efc577);paint.setStrokeWidth(dp(1.3f)/factor);hex(canvas,marker.x,marker.y,marker.radius+.10f);}
            drawLabel(canvas,tr("ЕВА","EVA"),marker.x,marker.y+.47f,marker.radius*1.35f,factor,GOLD);
        }else if(marker.radius*factor>=dp(marker.kind==HiveDiagramModel.SECTOR?28:16)){
            // Keep each label inside its own hex. Full names are shown in the native details.
            drawLabel(canvas,marker.name,marker.x,marker.y+(marker.kind==HiveDiagramModel.SECTOR?.59f:0),marker.radius*(marker.kind==HiveDiagramModel.SECTOR?1.12f:1.4f),factor,TEXT);
        }
    }
    private void drawAgent(Canvas canvas,HiveDiagramModel.Marker marker,float factor){
        paint.setStyle(Paint.Style.FILL);paint.setColor(marker.color);
        canvas.drawCircle(marker.x,marker.y,marker.radius,paint);
        if(marker.busy&&fresh()){
            paint.setStyle(Paint.Style.STROKE);paint.setColor(0xff80dfb4);paint.setStrokeWidth(dp(1.5f)/factor);
            canvas.drawCircle(marker.x,marker.y,marker.radius+dp(2)/factor,paint);
        }
    }
    private void drawLabel(Canvas canvas,String text,float x,float y,float max,float factor,int color){
        if(text==null||text.isEmpty())return;
        paint.setStyle(Paint.Style.FILL);paint.setColor(color);paint.setTextSize(dp(10.5f)/factor);
        paint.setTextAlign(Paint.Align.CENTER);
        if(paint.measureText(text)>max){
            String ellipsis="…";int count=paint.breakText(text,true,Math.max(0,max-paint.measureText(ellipsis)),null);
            if(count>0&&count<text.length()&&Character.isHighSurrogate(text.charAt(count-1)))count--;
            if(count<=0)return;text=text.substring(0,count)+ellipsis;
        }
        canvas.drawText(text,x,y-(paint.ascent()+paint.descent())/2f,paint);
    }
    private void hex(Canvas canvas,float cx,float cy,float radius){
        path.reset();
        for(int i=0;i<6;i++){
            double angle=Math.PI*i/3-Math.PI/2;
            float x=cx+radius*(float)Math.cos(angle),y=cy+radius*(float)Math.sin(angle);
            if(i==0)path.moveTo(x,y);else path.lineTo(x,y);
        }
        path.close();canvas.drawPath(path,paint);
    }
}
