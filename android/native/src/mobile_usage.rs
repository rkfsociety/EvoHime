//! Provider-reported tokens and conservative USD estimates.
//! DeepSeek official pricing checked 2026-12-15:
//! https://api-docs.deepseek.com/quick_start/pricing/
//! Integer nanodollars per token avoid rounding tiny charges to zero.
use serde_json::{json,Value};

#[derive(Default)]
pub(super) struct Totals{
    requests:u64,missing:u64,input:u64,output:u64,cached:u64,
    unknown_price:u64,priced:u64,cache_unknown:u64,min_nanos:u64,max_nanos:u64,request_at:Option<u64>,
    context_history:Vec<Value>,
}
impl Totals{
    pub(super) fn from_value(v:&Value)->Self{
        let n=|key:&str|v[key].as_u64().unwrap_or(0);
        Self{requests:n("requests"),missing:n("missing"),input:n("input"),output:n("output"),cached:n("cached"),
            unknown_price:n("unknown_price"),priced:n("priced"),cache_unknown:n("cache_unknown"),min_nanos:n("min_nanos"),max_nanos:n("max_nanos"),request_at:None,context_history:v["context_history"].as_array().map(|rows|rows.iter().rev().take(32).cloned().collect::<Vec<_>>().into_iter().rev().collect()).unwrap_or_default()}
    }
    pub(super) fn value(&self)->Value{
        json!({"requests":self.requests,"missing":self.missing,"input":self.input,"output":self.output,"cached":self.cached,
            "unknown_price":self.unknown_price,"priced":self.priced,"cache_unknown":self.cache_unknown,"min_nanos":self.min_nanos,"max_nanos":self.max_nanos,"context_history":self.context_history})
    }
    pub(super) fn start(&mut self){self.start_at(evohime_core::task_memory::now_millis());}
    fn start_at(&mut self,at:u64){
        self.request_at=Some(at);self.requests=self.requests.saturating_add(1);self.missing=self.missing.saturating_add(1);
        self.context_history.push(json!({"request":self.requests,"pending":true}));
        if self.context_history.len()>32{self.context_history.remove(0);}
    }
    pub(super) fn start_context(&mut self,model:&str,detail:&str){
        self.start();
        if let Some(row)=self.context_history.last_mut(){
            row["model"]=json!(model);
            if let Ok(context)=serde_json::from_str::<Value>(detail){
                // Only numeric fields from shared Core; never retain raw content.
                let mut categories=serde_json::Map::new();
                for key in ["files","terminal","reasoning","messages","memory","other_tools","instructions_tools","tool_catalog"]{
                    if let Some(tokens)=context["categories"][key].as_u64(){categories.insert(key.into(),json!(tokens));}
                }
                row["categories"]=Value::Object(categories);
                row["estimated_tokens"]=json!(context["estimated_tokens"].as_u64());
                row["compressed"]=json!(context["compressed"].as_bool().unwrap_or(false));
                row["partial"]=json!(context["partial"].as_bool().unwrap_or(false));
            }
        }
    }
    pub(super) fn response(&mut self,provider:&str,model:&str,usage:&Value){
        self.response_at(provider,model,usage,evohime_core::task_memory::now_millis());
    }
    fn response_at(&mut self,provider:&str,model:&str,usage:&Value,at:u64){
        let start=self.request_at.take();
        let prompt=usage["prompt_tokens"].as_u64();
        let cache=usage["cache_read_input_tokens"].as_u64().filter(|n|prompt.is_some_and(|input|*n<=input));
        if let Some(row)=self.context_history.last_mut().filter(|row|row["request"].as_u64()==Some(self.requests)){
            row["model"]=json!(model);row["input_tokens"]=json!(prompt);row["output_tokens"]=json!(usage["completion_tokens"].as_u64());
            row["cached_tokens"]=json!(cache);row["pending"]=json!(false);
        }
        let (Some(input),Some(output))=(prompt,usage["completion_tokens"].as_u64())else{return;};
        self.missing=self.missing.saturating_sub(1);
        self.input=self.input.saturating_add(input);self.output=self.output.saturating_add(output);
        let cached=usage["cache_read_input_tokens"].as_u64().filter(|n|*n<=input);
        if let Some(hit)=cached{self.cached=self.cached.saturating_add(hit);}else{self.cache_unknown=self.cache_unknown.saturating_add(1);}
        let estimate=if provider=="deepseek"{
            use evohime_model_gateway::pricing::{deepseek_peak_at,deepseek_cost_nano_usd,deepseek_cost_bounds_nano_usd};
            let peak=start.filter(|s|at>=*s&&at-*s<3_600_000).and_then(|s|{
                let a=deepseek_peak_at(s)?;let b=deepseek_peak_at(at)?;if a==b{Some(a)}else{None}
            });
            match (peak,cached){
                (Some(peak),Some(hit))=>deepseek_cost_nano_usd(model,input,output,hit,peak).map(|v|(v,v)),
                _=>deepseek_cost_bounds_nano_usd(model,input,output,cached),
            }
        }else{None};
        let Some((min,max))=estimate else {self.unknown_price=self.unknown_price.saturating_add(1);return;};
        self.priced=self.priced.saturating_add(1);
        self.min_nanos=self.min_nanos.saturating_add(min);self.max_nanos=self.max_nanos.saturating_add(max);
    }
}
pub(super) fn summary(v:&Value)->String{
    let t=Totals::from_value(v);
    if t.requests==0{return String::new();}
    let price=if t.priced>0{if t.min_nanos==t.max_nanos{format!("Оценка: ${:.9}",t.min_nanos as f64/1e9)}else{format!("Оценка: ${:.9}–${:.9}",t.min_nanos as f64/1e9,t.max_nanos as f64/1e9)}}else{"Стоимость неизвестна".to_owned()};
    let partial=if t.missing>0||t.unknown_price>0{" (неполные данные)"}else{""};
    let reported=t.requests.saturating_sub(t.missing);
    let cache_reported=reported.saturating_sub(t.cache_unknown);
    let tokens=if reported==0{"Токены: нет данных".to_owned()}else{
        format!("Всего токенов: {}; вход: {}; выход: {}{}",t.input.saturating_add(t.output),t.input,t.output,
            if t.missing>0{" (неполные данные)"}else{""})
    };
    let cache=if cache_reported==0{"из кеша: нет данных".to_owned()}else if t.missing>0||t.cache_unknown>0{
        format!("из кеша: {} (неполные данные)",t.cached)
    }else{
        let percent=if t.input>0{format!(" ({:.1}%)",100.0*t.cached as f64/t.input as f64)}else{String::new()};
        format!("из кеша: {}{}; вход без кеша: {}",t.cached,percent,t.input.saturating_sub(t.cached))
    };
    format!("Запросов: {}; {}; {}; ответы со статистикой: {}/{}; ответы с данными кеша: {}/{}; {}{}",
        t.requests,tokens,cache,reported,t.requests,cache_reported,t.requests,price,partial)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn context_history_is_per_request_and_round_trips(){
        let mut t=Totals::default();
        t.start_at(0);t.response_at("unorouter","free",&json!({"prompt_tokens":100,"completion_tokens":20,"cache_read_input_tokens":80}),1);
        t.start_at(2);t.response_at("unorouter","free",&json!({"prompt_tokens":50,"completion_tokens":5}),3);
        let v=t.value();
        assert_eq!(v["context_history"][1]["input_tokens"],50);
        assert!(v["context_history"][1]["cached_tokens"].is_null());
        assert_eq!(Totals::from_value(&v).value(),v);
        t.start_context("free",r#"{"estimated_tokens":100,"categories":{"files":60,"messages":40,"secret":12},"compressed":true}"#);
        let pending=t.value(); assert_eq!(pending["context_history"][2]["categories"]["files"],60);
        assert!(pending["context_history"][2]["categories"]["secret"].is_null());
        assert_eq!(pending["context_history"][2]["pending"],true);
    }
    #[test]fn known_off_peak_matches_export(){
        let mut t=Totals::default();let at=1797343200000u64;
        t.start_at(at);t.response_at("deepseek","deepseek-flash",&json!({"prompt_tokens":352289,"completion_tokens":65585,"cache_read_input_tokens":341888}),at+1000);
        assert_eq!(t.min_nanos,41936814);assert_eq!(t.max_nanos,41936814);
    }
    #[test]fn flash_and_pro_use_official_cache_rates(){
        let mut t=Totals::default();t.start_at(0);
        t.response_at("deepseek","deepseek-flash",&json!({"prompt_tokens":1000,"completion_tokens":200,"cache_read_input_tokens":800}),3_600_000);
        assert_eq!(t.min_nanos,152400);assert_eq!(t.max_nanos,304800);
        t.start_at(0);t.response_at("deepseek","deepseek-v4-pro",&json!({"prompt_tokens":1000,"completion_tokens":200,"cache_read_input_tokens":800}),3_600_000);
        assert_eq!(t.min_nanos,698000);assert_eq!(t.max_nanos,1396000);
        assert_eq!(t.input,2000);assert_eq!(t.output,400);assert_eq!(t.cached,1600);
    }
    #[test]fn unknown_rates_or_missing_usage_are_not_zero_cost(){
        let mut t=Totals::default();t.start_at(0);t.response("unorouter","deepseek-flash:free",&json!({"prompt_tokens":100,"completion_tokens":10}));t.start();
        assert_eq!(t.unknown_price,1);assert_eq!(t.missing,1);assert_eq!(t.priced,0);
        assert!(summary(&t.value()).contains("Стоимость неизвестна"));
    }
    #[test]fn summary_distinguishes_complete_partial_and_absent_usage(){
        let mut t=Totals::default();t.start_at(0);
        assert!(summary(&t.value()).contains("Токены: нет данных"));
        t.response_at("unorouter","free",&json!({"prompt_tokens":100,"completion_tokens":20,"cache_read_input_tokens":80}),1);
        let full=summary(&t.value());
        assert!(full.contains("Всего токенов: 120"));
        assert!(full.contains("из кеша: 80 (80.0%); вход без кеша: 20"));
        t.start_at(2);t.response_at("unorouter","free",&json!({"prompt_tokens":50,"completion_tokens":10}),3);
        let partial=summary(&t.value());
        assert!(partial.contains("из кеша: 80 (неполные данные)"));
        assert!(!partial.contains("вход без кеша:"));
        assert!(partial.contains("ответы с данными кеша: 1/2"));
    }
    #[test]fn missing_cache_is_bounded_and_totals_round_trip(){
        let mut t=Totals::default();t.start_at(0);t.response_at("deepseek","deepseek-flash",&json!({"prompt_tokens":1000,"completion_tokens":0}),3_600_000);
        assert_eq!(t.min_nanos,3000);assert_eq!(t.max_nanos,300000);
        assert_eq!(Totals::from_value(&t.value()).value(),t.value());
    }
}
