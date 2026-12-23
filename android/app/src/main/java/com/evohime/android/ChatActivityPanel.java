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
    private final LinearLayout timeline,contextInspector;
    private final Runnable exportTrace;
    private org.json.JSONObject contextUsage=new org.json.JSONObject();
    private final ProgressBar busy;
    private final long started=SystemClock.elapsedRealtime();
    private long stopped,restoredSeconds=-1,elapsedOffset;
    private int restoredCalls=-1,callOffset;
    private String restoredState="",usageText="",usageDetails="",usageWarning="";
    private boolean expanded,metricsExpanded;
    private final Runnable tick=new Runnable(){public void run(){
        updateHeader();if(!trace.finished()&&isAttachedToWindow())postDelayed(this,1000);
    }};
    ChatActivityPanel(Context context){this(context,null);}
    ChatActivityPanel(Context context,Runnable exportTrace){
        super(context);this.exportTrace=exportTrace;setOrientation(VERTICAL);setPadding(dp(12),dp(10),dp(12),dp(10));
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
        metrics.setFocusable(true);metrics.setOnClickListener(v->{metricsExpanded=!metricsExpanded;updateHeader();renderContextInspector();});
        addView(metrics,new LayoutParams(-1,-2));
        contextInspector=new LinearLayout(context);contextInspector.setOrientation(VERTICAL);contextInspector.setVisibility(GONE);addView(contextInspector,new LayoutParams(-1,-2));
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
        contextUsage=data;renderContextInspector();
    }
    private String ctxText(String ru,String en){return "en".equals(java.util.Locale.getDefault().getLanguage())?en:ru;}
    private TextView ctxLabel(String value){
        TextView label=new TextView(getContext());label.setText(value);label.setTextSize(12);label.setTextColor(0xffdbeafe);
        label.setPadding(dp(4),dp(3),dp(4),dp(3));return label;
    }
    private int contextMode=1;
    private boolean contextRaw;
    private boolean ctxEnglish(){return "en".equals(java.util.Locale.getDefault().getLanguage());}
    private String ctxNumber(long value){return value<0?"—":String.valueOf(value);}
    private String ctxShare(long value,long total){return total>0?String.format(java.util.Locale.ROOT,"%.1f%%",100.0*value/total):"—";}
    private long rowTokens(java.util.List<MobileContextPresentation.Row> rows,String key){
        for(MobileContextPresentation.Row row:rows)if(row.key.equals(key))return row.tokens;return -1;
    }
    private LinearLayout ctxStack(java.util.List<MobileContextPresentation.Row> rows,boolean horizontal){
        LinearLayout bar=new LinearLayout(getContext());bar.setOrientation(horizontal?HORIZONTAL:VERTICAL);
        for(MobileContextPresentation.Row row:rows){
            if(row.tokens<=0)continue;
            View block=new View(getContext());block.setBackgroundColor(MobileContextPresentation.color(row.key));
            bar.addView(block,new LayoutParams(horizontal?0:-1,horizontal?-1:0,(float)row.tokens));
        }
        return bar;
    }
    private View ctxTreemap(java.util.List<MobileContextPresentation.Row> rows,int depth){
        if(rows.size()==1){
            MobileContextPresentation.Row row=rows.get(0);
            TextView tile=ctxLabel(MobileContextPresentation.label(row.key,ctxEnglish())+"\n"+row.tokens);
            tile.setMaxLines(2);tile.setTextColor(0xff101723);tile.setBackgroundColor(MobileContextPresentation.color(row.key));tile.setGravity(Gravity.CENTER);
            tile.setContentDescription(tile.getText());
            tile.setOnClickListener(v->android.widget.Toast.makeText(getContext(),tile.getText(),android.widget.Toast.LENGTH_SHORT).show());
            return tile;
        }
        LinearLayout split=new LinearLayout(getContext());boolean horizontal=depth%2==0;split.setOrientation(horizontal?HORIZONTAL:VERTICAL);
        long total=0;for(MobileContextPresentation.Row row:rows)total+=row.tokens;
        int n=1;long first=rows.get(0).tokens;
        while(n<rows.size()-1&&first+rows.get(n).tokens/2.0<total/2.0)first+=rows.get(n++).tokens;
        split.addView(ctxTreemap(rows.subList(0,n),depth+1),new LayoutParams(horizontal?0:-1,horizontal?-1:0,(float)first));
        split.addView(ctxTreemap(rows.subList(n,rows.size()),depth+1),new LayoutParams(horizontal?0:-1,horizontal?-1:0,(float)(total-first)));
        return split;
    }
    private void ctxTable(String title,int from,int to,java.util.List<MobileContextPresentation.Row> rows,long total){
        long sum=0;
        for(int i=from;i<to;i++)sum+=Math.max(0,rowTokens(rows,MobileContextPresentation.KEYS[i]));
        contextInspector.addView(ctxLabel(title+" · "+sum));
        for(int i=from;i<to;i++){
            String key=MobileContextPresentation.KEYS[i];
            long tokens=rowTokens(rows,key);
            LinearLayout line=new LinearLayout(getContext());line.setGravity(Gravity.CENTER_VERTICAL);contextInspector.addView(line,new LayoutParams(-1,dp(32)));
            View dot=new View(getContext());dot.setBackgroundColor(MobileContextPresentation.color(key));line.addView(dot,new LayoutParams(dp(6),dp(6)));
            TextView name=ctxLabel(MobileContextPresentation.label(key,ctxEnglish()));name.setMaxLines(1);name.setEllipsize(android.text.TextUtils.TruncateAt.END);line.addView(name,new LayoutParams(0,-2,1));
            if(tokens>=0&&total>0){
                ProgressBar bar=new ProgressBar(getContext(),null,android.R.attr.progressBarStyleHorizontal);bar.setMax(1000);bar.setProgress((int)Math.round(1000.0*tokens/total));bar.setProgressTintList(ColorStateList.valueOf(MobileContextPresentation.color(key)));line.addView(bar,new LayoutParams(dp(44),dp(5)));
            }
            line.addView(ctxLabel(ctxNumber(tokens)+" · "+(tokens>=0?ctxShare(tokens,total):"—")),new LayoutParams(-2,-2));
            if(tokens>=0)line.setOnClickListener(v->android.widget.Toast.makeText(getContext(),MobileContextPresentation.label(key,ctxEnglish())+" · "+tokens+" · "+ctxText("оценка","estimate"),android.widget.Toast.LENGTH_SHORT).show());
        }
    }
    private void renderContextInspector(){
        contextInspector.setVisibility(metricsExpanded?VISIBLE:GONE);contextInspector.removeAllViews();
        if(!metricsExpanded)return;
        org.json.JSONArray history=contextUsage.optJSONArray("context_history");
        LinearLayout header=new LinearLayout(getContext());header.setGravity(Gravity.CENTER_VERTICAL);contextInspector.addView(header);
        header.addView(ctxLabel(ctxText("Контекст","Context")),new LayoutParams(0,-2,1));
        TextView raw=ctxLabel("Raw");raw.setOnClickListener(v->{contextRaw=!contextRaw;renderContextInspector();});header.addView(raw);
        if(exportTrace!=null){TextView export=ctxLabel(ctxText("Экспорт","Export"));export.setContentDescription(ctxText("Экспорт полного трейса чата","Export full chat trace"));export.setOnClickListener(v->exportTrace.run());header.addView(export);}
        TextView close=ctxLabel("×");close.setOnClickListener(v->{metricsExpanded=false;updateHeader();renderContextInspector();});header.addView(close);
        org.json.JSONObject latest=history!=null&&history.length()>0?history.optJSONObject(history.length()-1):null;
        long input=latest!=null&&latest.optLong("request")==contextUsage.optLong("requests")?MobileContextPresentation.current(latest):-1;
        java.util.List<MobileContextPresentation.Row> rows=input<0?new java.util.ArrayList<>():MobileContextPresentation.rows(latest);
        if(input<0)contextInspector.addView(ctxLabel(ctxText("Текущий контекст: нет данных","Current context: no data")));
        else{
            long cache=latest.optLong("cached_tokens",-1),actual=latest.optLong("input_tokens",-1);
            String percentage=actual>0&&cache>=0&&cache<=actual?ctxShare(cache,actual):"—";
            String type=MobileContextPresentation.actual(latest)?ctxText("факт","actual"):ctxText("оценка","estimate");
            TextView total=ctxLabel(latest.optString("model","")+" · "+input+" / — · "+type+" · "+ctxText("Кеш","Cache")+" "+percentage);
            total.setTextSize(15);contextInspector.addView(total);
            if(!rows.isEmpty()&&input>0){
                contextInspector.addView(ctxStack(rows,true),new LayoutParams(-1,dp(5)));
                contextInspector.addView(ctxTreemap(rows,0),new LayoutParams(-1,dp(116)));
            }
        }
        contextInspector.addView(ctxLabel(ctxText("Максимум контекста неизвестен; доли категорий — оценки Core.","Context limit unavailable; category shares are Core estimates.")));
        // A restored turn can contain provider changes. The active context
        // chart uses a single model; the exported trace retains every request.
        if(history!=null&&latest!=null){
            String selected=latest.optString("model","");
            org.json.JSONArray scoped=new org.json.JSONArray();
            for(int i=0;i<history.length();i++){
                org.json.JSONObject row=history.optJSONObject(i);
                if(row!=null&&!selected.isEmpty()&&selected.equals(row.optString("model","")))scoped.put(row);
            }
            history=scoped;
        }
        if(history!=null&&history.length()>0){
            LinearLayout modes=new LinearLayout(getContext());contextInspector.addView(modes);
            String[] labels={ctxText("Добавлено","Added"),ctxText("Всего","Total"),ctxText("Кеш","Cache")};
            for(int i=0;i<3;i++){final int mode=i;TextView toggle=ctxLabel(labels[i]);toggle.setTypeface(Typeface.DEFAULT,mode==contextMode?Typeface.BOLD:Typeface.NORMAL);toggle.setOnClickListener(v->{contextMode=mode;renderContextInspector();});modes.addView(toggle,new LayoutParams(0,-2,1));}
            contextInspector.addView(ctxLabel(ctxText("Динамика контекста","Context history")));
            int from=Math.max(0,history.length()-12);long max=1;
            java.util.List<java.util.List<MobileContextPresentation.Row>> bars=new java.util.ArrayList<>();
            long[] totals=new long[history.length()-from];
            for(int i=from;i<history.length();i++){
                org.json.JSONObject sample=history.optJSONObject(i),prior=i>0?history.optJSONObject(i-1):null;
                java.util.List<MobileContextPresentation.Row> parts=MobileContextPresentation.rows(sample);
                if(contextMode==0&&prior!=null&&sample!=null&&sample.optString("model").equals(prior.optString("model"))){
                    java.util.List<MobileContextPresentation.Row> before=MobileContextPresentation.rows(prior),added=new java.util.ArrayList<>();
                    for(MobileContextPresentation.Row row:parts){long n=row.tokens-Math.max(0,rowTokens(before,row.key));if(n>0)added.add(new MobileContextPresentation.Row(row.key,n));}parts=added;
                }
                if(contextMode==2){parts=new java.util.ArrayList<>();long value=sample==null?-1:sample.optLong("cached_tokens",-1);if(value>=0)parts.add(new MobileContextPresentation.Row("unallocated",value));}
                long n=0;for(MobileContextPresentation.Row row:parts)n+=row.tokens;
                bars.add(parts);totals[i-from]=n;max=Math.max(max,n);
            }
            LinearLayout chart=new LinearLayout(getContext());chart.setGravity(Gravity.BOTTOM);contextInspector.addView(chart,new LayoutParams(-1,dp(76)));
            for(int i=from;i<history.length();i++){
                org.json.JSONObject sample=history.optJSONObject(i);if(sample==null)continue;
                LinearLayout column=new LinearLayout(getContext());column.setOrientation(VERTICAL);column.setGravity(Gravity.BOTTOM|Gravity.CENTER_HORIZONTAL);chart.addView(column,new LayoutParams(0,-1,1));
                LinearLayout bar=ctxStack(bars.get(i-from),false);column.addView(bar,new LayoutParams(dp(12),dp((int)Math.max(1,54*totals[i-from]/max))));
                String info="#"+sample.optLong("request")+" · "+ctxNumber(MobileContextPresentation.current(sample))+" · "+ctxText("Кеш","Cache")+" "+ctxNumber(sample.optLong("cached_tokens",-1));
                bar.setContentDescription(info);bar.setOnClickListener(v->android.widget.Toast.makeText(getContext(),info,android.widget.Toast.LENGTH_SHORT).show());
                column.addView(ctxLabel((sample.optBoolean("compressed")?"↓":"")+sample.optLong("request")),new LayoutParams(-2,-2));
            }
        }
        ctxTable(ctxText("Сессия","Session"),0,8,rows,input);
        ctxTable(ctxText("Настройки и правила","Settings and rules"),8,MobileContextPresentation.KEYS.length,rows,input);
        if(contextRaw&&latest!=null){TextView detail=ctxLabel(latest.toString());detail.setTextIsSelectable(true);contextInspector.addView(detail);}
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
        java.util.List<String> history=trace.historyRows();
        int hidden=Math.max(0,history.size()-limit);
        for(String event:history.subList(hidden,history.size()))addEvent(event);
        boolean hasDetails=history.size()>ChatSurfacePresentation.visibleActivityRows(false)||trace.omittedRows()>0;
        toggle.setVisibility(hasDetails?VISIBLE:GONE);
        toggle.setText(expanded?"Свернуть историю  ▴":"История действий ("+history.size()+")  ▾");
        toggle.setContentDescription(toggle.getText());
        details.setVisibility(expanded&&(hidden>0||trace.omittedRows()>0)?VISIBLE:GONE);
        if(expanded&&(hidden>0||trace.omittedRows()>0)){
            String prefix=trace.omittedRows()>0||restoredSeconds>=0?"Показаны последние сохранённые действия (до 160 событий).\n\n":"";
            // Avoid duplicating the visible recent tail in the expanded history.
            details.setText(prefix+android.text.TextUtils.join("\n\n",history.subList(0,hidden)));
        }
    }
    @Override protected void onAttachedToWindow(){super.onAttachedToWindow();removeCallbacks(tick);if(!trace.finished())post(tick);}
    @Override protected void onDetachedFromWindow(){removeCallbacks(tick);super.onDetachedFromWindow();}
}
