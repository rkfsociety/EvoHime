package com.evohime.android;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RadialGradient;
import android.graphics.Shader;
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
    private static final int GOLD=0xffefc577, TEXT=0xffeeeaf5, MUTED=0xffb6aec5, PANEL=0xff141728;
    private static final float MIN_ZOOM=1f,MAX_ZOOM=3.5f;
    private final Paint paint=new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path path=new Path();
    private Shader backgroundGlow;
    private View zoomControls,legend;
    private int expandedHeight;
    private final java.util.Set<Integer> orbitRings=new java.util.TreeSet<>();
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

    void bindChrome(View controls,View legendView,int heightDp){
        zoomControls=controls;legend=legendView;expandedHeight=heightDp;updateChrome();
    }
    private void updateChrome(){
        boolean compact=model==null||model.compactMap();
        if(zoomControls!=null)zoomControls.setVisibility(compact?GONE:VISIBLE);
        if(legend!=null)legend.setVisibility(compact?GONE:VISIBLE);
        android.view.ViewGroup.LayoutParams lp=getLayoutParams();
        if(lp!=null&&expandedHeight>0){
            int h=Math.round(dp(compact?156:expandedHeight));
            if(lp.height!=h){lp.height=h;setLayoutParams(lp);}
        }
    }

    private boolean fresh(){return model!=null&&SystemClock.elapsedRealtime()-modelAt<8000L;}
    private void updateCaption(){if(caption!=null&&model!=null){String text=model.caption(english);if(!fresh())text=tr("Последнее наблюдение · ожидается обновление","Last observation · awaiting update")+"\n"+text;if(!text.contentEquals(caption.getText()))caption.setText(text);}}

    void setModel(HiveDiagramModel next){
        if(next==null||model==null||!next.projectId.equals(model.projectId)){
            selectedId="";zoom=1;panX=panY=0;
        }
        model=next;modelAt=SystemClock.elapsedRealtime();
        removeCallbacks(expireModel);if(next!=null)postDelayed(expireModel,8000L);
        markers=next==null?Collections.emptyMap():next.orbitalMarkers();
        bounds=HiveDiagramModel.bounds(markers);
        orbitRings.clear();
        for(HiveDiagramModel.Marker marker:markers.values())if(marker.kind==HiveDiagramModel.SECTOR||marker.kind==HiveDiagramModel.MODULE)
            orbitRings.add(Math.round((float)Math.hypot(marker.x,marker.y)*100));
        if(!markers.containsKey(selectedId))selectedId="";
        if(next!=null&&next.compactMap()&&markers.size()==1)
            selectedId=markers.keySet().iterator().next();
        updateChrome();clampPan();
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
    @Override protected void onSizeChanged(int w,int h,int oldw,int oldh){
        super.onSizeChanged(w,h,oldw,oldh);
        backgroundGlow=new RadialGradient(w/2f,h/2f,Math.max(1,Math.max(w,h)*.70f),
                new int[]{0xff30304d,0xff1a1d32,PANEL},new float[]{0f,.52f,1f},Shader.TileMode.CLAMP);
        clampPan();
    }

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
        String next=markers.size()>1?tr("\nСледующий объект ›","\nNext object ›"):"";
        if(model==null){detailsText(tr("Карта пока недоступна","Map is not available yet"));details.setClickable(false);return;}
        details.setClickable(markers.size()>1);
        if(marker==null){detailsText(markers.isEmpty()?tr("Нет наблюдаемых объектов","No observed objects"):
                tr("Нажмите на объект карты, чтобы увидеть его состояние","Tap a map object to inspect its state")+next);return;}
        String text;
        switch(marker.kind){
            case HiveDiagramModel.QUEEN:
                text=tr("ЕВА · Королева","EVA · Queen")+" · "+(model.paused?tr("Пауза","Paused"):marker.busy?tr("Работает","Working"):tr("Ожидание","Idle"));
                break;
            case HiveDiagramModel.AGENT:
                text=SettingsPresentation.hiveAgentName(marker.name,english)+" · "+role(marker.detail)+" · "+(marker.busy?tr("Занят","Busy"):tr("Свободен","Idle"));
                break;
            case HiveDiagramModel.SECTOR:
                text=tr("Сектор","Sector")+" · "+marker.name+(marker.detail.isEmpty()?"":" · "+role(marker.detail));
                break;
            default:
                text=tr("Модуль","Module")+" · "+marker.name+(marker.detail.isEmpty()?"":" · "+marker.detail)+
                        " · "+tr("Файлов ","Files ")+marker.files;
        }
        if(!fresh())text=tr("Последнее наблюдение","Last observation")+" · "+text;
        if(model.compactMap())text+="\n"+tr("Агенты появятся, когда начнётся работа проекта.","Agents will appear when project work begins.");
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
        paint.setStyle(Paint.Style.FILL);paint.setShader(backgroundGlow);
        if(backgroundGlow!=null)canvas.drawRoundRect(0,0,getWidth(),getHeight(),dp(16),dp(16),paint);
        paint.setShader(null);
        if(model==null||markers.isEmpty()){
            paint.setStyle(Paint.Style.FILL);paint.setColor(MUTED);paint.setTextSize(dp(14));paint.setTextAlign(Paint.Align.CENTER);
            canvas.drawText(tr("Нет данных карты","No map data"),getWidth()/2f,getHeight()/2f,paint);
            return;
        }
        float factor=scale();
        canvas.save();
        canvas.translate(getWidth()/2f+panX,getHeight()/2f+panY);
        canvas.scale(factor,factor);canvas.translate(-centerX(),-centerY());
        drawOrbits(canvas,factor);
        for(HiveDiagramModel.Link edge:model.edges())drawLink(canvas,edge,factor,false);
        for(HiveDiagramModel.Marker marker:markers.values())if(marker.kind!=HiveDiagramModel.AGENT)drawCell(canvas,marker,factor);
        if(fresh())for(HiveDiagramModel.Link pulse:model.dispatches())drawLink(canvas,pulse,factor,true);
        for(HiveDiagramModel.Marker marker:markers.values())if(marker.kind==HiveDiagramModel.AGENT)drawAgent(canvas,marker,factor);
        HiveDiagramModel.Marker selected=markers.get(selectedId);
        if(selected!=null){
            paint.setStyle(Paint.Style.STROKE);paint.setColor(TEXT);paint.setStrokeWidth(dp(2)/factor);
            if(selected.kind==HiveDiagramModel.AGENT)canvas.drawCircle(selected.x,selected.y,selected.radius+dp(4)/factor,paint);
            else if(selected.kind==HiveDiagramModel.QUEEN)canvas.drawCircle(selected.x,selected.y,selected.radius+dp(3)/factor,paint);
            else hex(canvas,selected.x,selected.y,selected.radius+dp(3)/factor);
        }
        canvas.restore();
        // Pulses animate only while the native snapshot actually contains an active dispatch,
        // never as a percentage of delivery or in an inactive/paused city.
        if(isShown()&&fresh()&&!model.paused&&!model.dispatches().isEmpty()&&ValueAnimator.areAnimatorsEnabled())postInvalidateDelayed(33);
    }
    private void drawOrbits(Canvas canvas,float factor){
        paint.setStyle(Paint.Style.STROKE);paint.setStrokeWidth(dp(.9f)/factor);paint.setColor(0x446e83b5);
        for(int ring:orbitRings)canvas.drawCircle(0,0,ring/100f,paint);
        paint.setColor(0x335da8cb);canvas.drawCircle(0,0,1.10f,paint);
        paint.setColor(0x44efc577);canvas.drawCircle(0,0,.98f,paint);
    }
    private void drawLink(Canvas canvas,HiveDiagramModel.Link link,float factor,boolean pulse){
        HiveDiagramModel.Marker from=model.endpoint(markers,link,true),to=model.endpoint(markers,link,false);
        if(from==null||to==null)return;
        int color=link.kind.equals("file_access")?("write".equals(link.access)?0xffffba85:0xff91d8ee):
                link.kind.equals("analysis")?0xffb7aaff:link.kind.equals("report")?0xff80dfb4:GOLD;
        paint.setStyle(Paint.Style.STROKE);
        paint.setStrokeWidth(dp(pulse?1.8f:1f)/factor);
        paint.setColor(pulse?color:link.active&&fresh()?0x9980dfb4:0x506f7794);
        float dx=to.x-from.x,dy=to.y-from.y;
        float bend=Math.min(.22f,1f/Math.max(1f,(float)Math.hypot(dx,dy)));
        float cx=(from.x+to.x)/2f-dy*bend,cy=(from.y+to.y)/2f+dx*bend;
        path.reset();path.moveTo(from.x,from.y);path.quadTo(cx,cy,to.x,to.y);canvas.drawPath(path,paint);
        if(pulse){
            float phase=ValueAnimator.areAnimatorsEnabled()?(SystemClock.uptimeMillis()%1500L)/1500f:.5f;
            float t=1-phase;
            float x=t*t*from.x+2*t*phase*cx+phase*phase*to.x,y=t*t*from.y+2*t*phase*cy+phase*phase*to.y;
            paint.setStyle(Paint.Style.FILL);paint.setColor(color);
            canvas.drawCircle(x,y,dp(3.2f)/factor,paint);
        }
    }
    private void drawCell(Canvas canvas,HiveDiagramModel.Marker marker,float factor){
        int color=marker.color;
        if(marker.kind==HiveDiagramModel.MODULE){moduleHsv[0]=marker.hue;color=Color.HSVToColor(moduleHsv);}
        if(marker.kind==HiveDiagramModel.QUEEN){
            paint.setStyle(Paint.Style.FILL);paint.setColor(0x28efc577);
            canvas.drawCircle(marker.x,marker.y,marker.radius*.92f,paint);
            paint.setColor(0xff211d30);canvas.drawCircle(marker.x,marker.y,marker.radius*.73f,paint);
            paint.setStyle(Paint.Style.STROKE);paint.setColor(0xaaefc577);paint.setStrokeWidth(dp(1.3f)/factor);
            canvas.drawCircle(marker.x,marker.y,marker.radius*.73f,paint);
            paint.setStyle(Paint.Style.FILL);paint.setColor(0xffa66e3a);
            hex(canvas,marker.x,marker.y+.07f,.43f);
            paint.setColor(0xffffd990);hex(canvas,marker.x,marker.y-.06f,.43f);
            paint.setColor(0xfffff1c8);hex(canvas,marker.x,marker.y-.06f,.25f);
            if(marker.busy&&fresh()){paint.setStyle(Paint.Style.STROKE);paint.setColor(0xcc80dfb4);paint.setStrokeWidth(dp(1.3f)/factor);canvas.drawCircle(marker.x,marker.y,marker.radius,paint);}
            drawLabel(canvas,tr("ЕВА","EVA"),marker.x,marker.y+1.24f,2.4f,factor,GOLD);
            return;
        }
        paint.setStyle(Paint.Style.FILL);paint.setColor(0xff15192c);
        hex(canvas,marker.x,marker.y+.12f,marker.radius);
        paint.setColor((color&0x00ffffff)|0x2d000000);hex(canvas,marker.x,marker.y,marker.radius);
        paint.setStyle(Paint.Style.STROKE);paint.setColor((color&0x00ffffff)|0xba000000);paint.setStrokeWidth(dp(1.1f)/factor);
        hex(canvas,marker.x,marker.y,marker.radius);
        paint.setStyle(Paint.Style.FILL);paint.setColor(color);
        canvas.drawCircle(marker.x,marker.y,marker.kind==HiveDiagramModel.MODULE?.13f:.19f,paint);
        if(marker.radius*factor>=dp(marker.kind==HiveDiagramModel.SECTOR?23:15)){
            drawLabel(canvas,marker.name,marker.x,marker.y+marker.radius*.63f,marker.radius*1.4f,factor,TEXT);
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
