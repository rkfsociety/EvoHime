package com.evohime.android;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Typeface;
import android.graphics.drawable.GradientDrawable;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.View;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.TextView;

/** Live activity timeline. Current action and recent events are always visible. */
final class ChatActivityPanel extends LinearLayout {
    private final ChatActivityTrace trace=new ChatActivityTrace();
    private final TextView current,metrics,toggle,details;
    private final LinearLayout timeline;
    private final ProgressBar busy;
    private final long started=SystemClock.elapsedRealtime();
    private long stopped,restoredSeconds=-1,elapsedOffset;
    private int restoredCalls=-1,callOffset;
    private String restoredState="",usageText="",usageDetails="",usageWarning="";
    private boolean expanded,metricsExpanded;
    private final Runnable tick=new Runnable(){public void run(){
        updateHeader();if(!trace.finished()&&isAttachedToWindow())postDelayed(this,1000);
    }};
    ChatActivityPanel(Context context){
        super(context);setOrientation(VERTICAL);setPadding(dp(12),dp(10),dp(12),dp(10));
        GradientDrawable surface=new GradientDrawable(GradientDrawable.Orientation.TL_BR,new int[]{0xff1d3953,0xff14263b,0xff112134});surface.setStroke(dp(1),0x997bb6d7);surface.setCornerRadius(dp(24));setBackground(surface);
        LinearLayout header=new LinearLayout(context);header.setGravity(Gravity.CENTER_VERTICAL);
        busy=new ProgressBar(context,null,android.R.attr.progressBarStyleSmall);
        busy.setIndeterminateTintList(ColorStateList.valueOf(0xff91d8ee));
        LinearLayout.LayoutParams icon=new LinearLayout.LayoutParams(dp(24),dp(24));icon.rightMargin=dp(10);header.addView(busy,icon);
        current=new TextView(context);current.setTextSize(15);current.setTypeface(Typeface.DEFAULT,Typeface.BOLD);current.setTextColor(0xffe6edff);
        header.addView(current,new LinearLayout.LayoutParams(0,-2,1));addView(header,new LayoutParams(-1,-2));

        timeline=new LinearLayout(context);timeline.setOrientation(VERTICAL);timeline.setPadding(0,dp(4),0,dp(4));
        toggle=new TextView(context);toggle.setTextSize(13);toggle.setTextColor(0xff91d8ee);toggle.setPadding(dp(4),dp(6),dp(4),dp(6));toggle.setMinHeight(dp(48));toggle.setGravity(Gravity.CENTER_VERTICAL);toggle.setFocusable(true);
        toggle.setOnClickListener(v->{expanded=!expanded;refresh();});addView(toggle,new LayoutParams(-1,-2));
        details=new TextView(context);details.setTextColor(0xffaebed8);details.setTextSize(13);details.setLineSpacing(dp(2),1.1f);details.setPadding(dp(4),dp(4),dp(4),dp(12));details.setTextIsSelectable(true);details.setVisibility(GONE);addView(details,new LayoutParams(-1,-2));
        addView(timeline,new LayoutParams(-1,-2));

        metrics=new TextView(context);metrics.setTextColor(0xffa5b4cf);metrics.setTextSize(12);metrics.setLineSpacing(dp(2),1.05f);
        metrics.setPadding(dp(10),dp(8),dp(10),dp(8));metrics.setMinHeight(dp(48));
        GradientDrawable bg=new GradientDrawable();bg.setColor(0x402a4a68);bg.setStroke(dp(1),0x405e8fb3);bg.setCornerRadius(dp(16));metrics.setBackground(bg);
        metrics.setFocusable(true);metrics.setOnClickListener(v->{metricsExpanded=!metricsExpanded;updateHeader();});
        addView(metrics,new LayoutParams(-1,-2));
        refresh();
    }
    private int dp(int value){return Math.round(value*getResources().getDisplayMetrics().density);}
    void accept(String kind,String detail){
        if("usage_total".equals(kind)){try{setUsage(new org.json.JSONObject(detail));}catch(org.json.JSONException ignored){}updateHeader();return;}
        if("usage_warning".equals(kind)){usageWarning=detail;updateHeader();return;}
        // Provider reasoning is not an authoritative action. Do not mix it into the activity timeline.
        if("reasoning".equals(kind))return;
        trace.accept(kind,detail);
        refresh();
    }
    void cancelled(){restoredState="Остановлено";finish(false);}
    void finish(boolean success){trace.finish(success);stopped=SystemClock.elapsedRealtime();removeCallbacks(tick);refresh();}
    private void setUsage(org.json.JSONObject data){
        usageText=ChatUsageText.format(data,false);usageDetails=ChatUsageText.format(data,true);
    }
    private void seed(org.json.JSONObject data){
        org.json.JSONArray steps=data.optJSONArray("steps");
        if(steps!=null)for(int i=0;i<steps.length();i++){
            org.json.JSONObject step=steps.optJSONObject(i);if(step!=null)trace.accept(step.optString("kind"),step.optString("detail"));
        }
        org.json.JSONObject usage=data.optJSONObject("usage");if(usage!=null)setUsage(usage);
    }
    void resume(org.json.JSONObject data){
        seed(data);trace.accept("attempt_resumed","");
        elapsedOffset=Math.max(0,data.optLong("seconds"));
        callOffset=Math.max(0,data.optInt("calls")-trace.calls());
        refresh();
    }
    void restore(org.json.JSONObject data){
        seed(data);
        String state=data.optString("state");
        restoredSeconds=Math.max(0,data.optLong("seconds"));restoredCalls=Math.max(0,data.optInt("calls"));
        restoredState=state.equals("cancelled")?"Отменено":state.equals("interrupted")?"Работа прервана":state.equals("failed")?"Ошибка выполнения":"";
        if(state.equals("partial"))trace.accept("partial","");
        if(state.equals("prepared"))trace.accept("prepared","");
        finish(state.equals("completed")||state.equals("partial")||state.equals("prepared"));
    }
    private void updateHeader(){
        long seconds=restoredSeconds>=0?restoredSeconds:elapsedOffset+((stopped==0?SystemClock.elapsedRealtime():stopped)-started)/1000;
        String time=seconds<60?seconds+" с":(seconds/60)+" мин "+(seconds%60)+" с";
        int calls=restoredCalls>=0?restoredCalls:callOffset+trace.calls();
        String action=restoredState.isEmpty()?trace.current():restoredState;
        current.setText(action);
        current.setTextColor(trace.failed()?0xffe6aaa8:trace.limited()?0xffffc38a:0xffe6edff);
        current.setContentDescription(action);
        String summary=time+" · Инструменты: "+calls;
        if(!usageText.isEmpty()){
            summary+="\n"+(metricsExpanded?usageDetails+"  ▴":ChatSurfacePresentation.compactUsage(usageText)+"  ▾");
        }
        metrics.setText(summary+(usageWarning.isEmpty()?"":"\n"+usageWarning));
        metrics.setClickable(!usageText.isEmpty());metrics.setFocusable(!usageText.isEmpty());
        metrics.setContentDescription(metrics.getText()+(usageText.isEmpty()?"":", "+(metricsExpanded?"свернуть статистику":"раскрыть статистику")));
        busy.setVisibility(trace.finished()?View.GONE:View.VISIBLE);
    }
    private void addEvent(String event){
        LinearLayout line=new LinearLayout(getContext());line.setGravity(Gravity.TOP);line.setPadding(0,dp(5),0,dp(5));
        String mark="·";int color=0xffaebed8;
        if(event.startsWith("Готово · ")){mark="✓";color=0xff80dfb4;}
        else if(event.startsWith("Ошибка · ")||event.startsWith("Прервано · ")){mark="!";color=0xffe6aaa8;}
        else if(event.startsWith("Выполняется · ")){mark="●";color=0xff91d8ee;}
        TextView icon=new TextView(getContext());icon.setText(mark);icon.setTextSize(14);icon.setTextColor(color);icon.setGravity(Gravity.CENTER_HORIZONTAL);
        line.addView(icon,new LinearLayout.LayoutParams(dp(24),-2));
        TextView label=new TextView(getContext());label.setText(event);label.setTextSize(13);label.setTextColor(event.startsWith("Выполняется · ")?0xffe6edff:0xffaebed8);label.setLineSpacing(dp(2),1f);
        line.addView(label,new LinearLayout.LayoutParams(0,-2,1));timeline.addView(line,new LayoutParams(-1,-2));
    }
    private void refresh(){
        updateHeader();timeline.removeAllViews();
        int limit=ChatSurfacePresentation.visibleActivityRows(expanded);
        for(String event:trace.recentRows(limit))addEvent(event);
        int hidden=Math.max(0,trace.rows().size()-limit);
        boolean hasDetails=trace.rows().size()>ChatSurfacePresentation.visibleActivityRows(false)||trace.omittedRows()>0;
        toggle.setVisibility(hasDetails?VISIBLE:GONE);
        toggle.setText(expanded?"Свернуть историю  ▴":"История действий ("+trace.rows().size()+")  ▾");
        toggle.setContentDescription(toggle.getText());
        details.setVisibility(expanded&&(hidden>0||trace.omittedRows()>0)?VISIBLE:GONE);
        if(expanded&&(hidden>0||trace.omittedRows()>0)){
            String prefix=trace.omittedRows()>0||restoredSeconds>=0?"Показаны последние сохранённые действия (до 160 событий).\n\n":"";
            // Avoid duplicating the visible recent tail in the expanded history.
            details.setText(prefix+android.text.TextUtils.join("\n\n",trace.rows().subList(0,hidden)));
        }
    }
    @Override protected void onAttachedToWindow(){super.onAttachedToWindow();removeCallbacks(tick);if(!trace.finished())post(tick);}
    @Override protected void onDetachedFromWindow(){removeCallbacks(tick);super.onDetachedFromWindow();}
}
